//! A separate Desktop authentication home. Terminal CODEX_HOME is never changed.
use std::os::windows::process::CommandExt;
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};

pub fn home() -> io::Result<PathBuf> {
    // The installed Desktop process is shared by this Windows user. Signing
    // into MuIsland must not point detection at a new, empty Desktop home.
    Ok(crate::profiles::guest_base()?.join("codex-desktop-home"))
}

fn powershell(script: &str, vars: &[(&str, &std::ffi::OsStr)]) -> io::Result<()> {
    let mut command = Command::new("powershell.exe");
    command
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .creation_flags(0x08000000);
    for (key, value) in vars {
        command.env(key, value);
    }
    let output = command.output()?;
    if output.status.success() {
        Ok(())
    } else {
        Err(io::Error::other(
            "Could not prepare the isolated Codex Desktop home or shortcut.",
        ))
    }
}

/// Share existing working data, but keep authentication and runtime sockets separate.
/// SQLite explicitly uses the original home, including its WAL and SHM files.
fn initialize(source: &Path, dest: &Path) -> io::Result<()> {
    fs::create_dir_all(dest)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str == "auth.json"
            || name_str.starts_with("auth.json.")
            || matches!(
                name_str.as_ref(),
                "tmp" | "app-server-control" | ".muisland-ready"
            )
            || name_str.ends_with(".sock")
            || name_str.ends_with(".lock")
            || name_str.ends_with(".sqlite")
            || name_str.contains(".sqlite-")
            || name_str.ends_with(".db")
            || name_str.contains(".db-")
        {
            continue;
        }
        let target = dest.join(&name);
        if fs::symlink_metadata(&target).is_ok() {
            continue;
        }
        if entry.path().is_dir() {
            // Junctions work without administrator privileges or Developer Mode.
            // Paths are environment values, never interpolated into shell code.
            powershell(
                "$ErrorActionPreference='Stop'; New-Item -ItemType Junction -Path $env:MUISLAND_LINK_PATH -Value $env:MUISLAND_LINK_SOURCE | Out-Null",
                &[("MUISLAND_LINK_PATH", target.as_os_str()), ("MUISLAND_LINK_SOURCE", entry.path().as_os_str())],
            )?;
        } else if entry.path().is_file() {
            fs::copy(entry.path(), target)?;
        }
    }
    if !dest.join("auth.json").exists() {
        match fs::read(source.join("auth.json")) {
            Ok(bytes) => crate::profiles::write_atomic(&dest.join("auth.json"), &bytes)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    crate::profiles::write_atomic(&dest.join(".muisland-ready"), b"1")
}

pub fn prepare() -> io::Result<()> {
    let dest = home()?;
    let source = crate::codex::home()?;
    if dest.starts_with(&source) {
        return Err(io::Error::other(
            "Codex Desktop home must be outside the Terminal home.",
        ));
    }
    crate::profiles::write_atomic(
        &crate::profiles::guest_base()?.join("codex-terminal-home.json"),
        &serde_json::to_vec(&source).map_err(io::Error::other)?,
    )?;
    if !dest.join(".muisland-ready").is_file() {
        initialize(&source, &dest)?;
    }
    crate::codex::reconcile_desktop_auth()?;
    // A dedicated shortcut is required: the Store shortcut inherits Terminal's home.
    let shortcut = PathBuf::from(
        std::env::var_os("APPDATA").ok_or_else(|| io::Error::other("APPDATA missing"))?,
    )
    .join("Microsoft/Windows/Start Menu/Programs/Codex Desktop (Muisland).lnk");
    let exe = std::env::current_exe()?;
    powershell(
        "$ErrorActionPreference='Stop'; $s=(New-Object -ComObject WScript.Shell).CreateShortcut($env:MUISLAND_SHORTCUT); $s.TargetPath=$env:MUISLAND_EXE; $s.Arguments='--open-codex-desktop'; $s.Description='Codex Desktop with a separate sign-in from Terminal'; $s.Save()",
        &[("MUISLAND_SHORTCUT", shortcut.as_os_str()), ("MUISLAND_EXE", exe.as_os_str())],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn initialization_separates_auth_and_shares_sessions_without_copying_databases() {
        let root = std::env::temp_dir().join(format!(
            "muisland-isolation-{}-{}",
            std::process::id(),
            crate::accounts::now()
        ));
        let source = root.join("source");
        let dest = root.join("desktop");
        fs::create_dir_all(source.join("sessions")).unwrap();
        fs::write(source.join("auth.json"), b"terminal-auth").unwrap();
        fs::write(source.join("config.toml"), b"model = 'example'").unwrap();
        fs::write(source.join("state_5.sqlite"), b"database").unwrap();
        initialize(&source, &dest).unwrap();
        fs::write(dest.join("auth.json"), b"desktop-auth").unwrap();
        fs::write(dest.join("sessions/one.jsonl"), b"shared-session").unwrap();
        assert_eq!(
            fs::read(source.join("auth.json")).unwrap(),
            b"terminal-auth"
        );
        assert_eq!(
            fs::read(source.join("sessions/one.jsonl")).unwrap(),
            b"shared-session"
        );
        assert!(!dest.join("state_5.sqlite").exists());
        // Retrying preparation preserves the independent Desktop sign-in.
        initialize(&source, &dest).unwrap();
        assert_eq!(fs::read(dest.join("auth.json")).unwrap(), b"desktop-auth");
        // Remove the junction itself before recursively deleting the test directory.
        fs::remove_dir(dest.join("sessions")).unwrap();
        fs::remove_dir_all(root).unwrap();
    }
}

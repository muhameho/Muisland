//! Embedded account-transfer dialogs. The child owns the store while the host
//! pauses writes and reloads settings after the dialog closes.
use std::{
    fs, io,
    os::windows::process::CommandExt,
    path::PathBuf,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

struct Runtime(PathBuf);
impl Runtime {
    fn create() -> io::Result<Self> {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "muisland-transfer-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir(&path)?;
        let runtime = Self(path);
        fs::create_dir(runtime.0.join("scripts"))?;
        for (name, source) in [
            ("transfer-accounts.ps1", include_str!("../transfer-accounts.ps1")),
            ("scripts/AccountTransfer.cs", include_str!("../scripts/AccountTransfer.cs")),
            ("scripts/AccountTransferGui.ps1", include_str!("../scripts/AccountTransferGui.ps1")),
            ("scripts/AccountTransfer.ar.json", include_str!("../scripts/AccountTransfer.ar.json")),
            ("scripts/AccountTransferHost.cs", include_str!("../scripts/AccountTransferHost.cs")),
            ("scripts/CompileTransferHost.ps1", include_str!("../scripts/CompileTransferHost.ps1")),
        ] {
            fs::write(runtime.0.join(name), source)?;
        }
        Ok(runtime)
    }
    fn powershell(&self, script: &str) -> Command {
        let powershell = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
            .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        let mut command = Command::new(powershell);
        command
            .creation_flags(0x0800_0000)
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-STA", "-WindowStyle", "Hidden", "-File"])
            .arg(self.0.join(script));
        command
    }
    fn command(&self, owner: usize, language: usize) -> io::Result<Command> {
        let mut command = self.powershell("transfer-accounts.ps1");
        command
            .arg("-StorePath")
            .arg(crate::profiles::base()?)
            .arg("-OwnerPid")
            .arg(std::process::id().to_string())
            .arg("-OwnerWindow")
            .arg(owner.to_string())
            .arg("-Language")
            .arg(language.min(1).to_string());
        Ok(command)
    }
}
impl Drop for Runtime {
    fn drop(&mut self) {
        // This directory is created exclusively above and only contains code.
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn recover(runtime: &Runtime, owner: usize, language: usize) -> Result<(), String> {
    let journal = crate::profiles::base()
        .map_err(|e| e.to_string())?
        .as_os_str().to_os_string();
    let mut journal = journal;
    journal.push(".transfer-journal.json");
    let journal = PathBuf::from(journal);
    if !journal.exists() {
        return Ok(());
    }
    let recovery = runtime
        .command(owner, language).map_err(|e| e.to_string())?
        .arg("-RecoverOnly")
        .output()
        .map_err(|e| e.to_string())?;
    if recovery.status.success() {
        Ok(())
    } else {
        Err("Account transfer recovery failed. The previous store backup has been kept.".into())
    }
}

pub fn show(export: bool, owner: usize, language: usize) -> Result<bool, String> {
    let runtime = Runtime::create().map_err(|e| e.to_string())?;
    let compiler = runtime.powershell("scripts/CompileTransferHost.ps1")
        .output()
        .map_err(|e| e.to_string())?;
    if !compiler.status.success() {
        return Err(format!("Could not prepare account transfer. {}", String::from_utf8_lossy(&compiler.stderr)));
    }
    let output = Command::new(runtime.0.join("MuislandTransfer.exe"))
        .creation_flags(0x0800_0000)
        .arg(runtime.0.join("transfer-accounts.ps1"))
        .arg(if export { "export" } else { "import" })
        .arg(owner.to_string())
        .arg(std::process::id().to_string())
        .arg(language.min(1).to_string())
        .arg(crate::profiles::base().map_err(|e| e.to_string())?)
        .output()
        .map_err(|e| e.to_string())?;
    recover(&runtime, owner, language)?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(2) => Ok(false),
        _ => {
            let detail = String::from_utf8_lossy(&output.stderr);
            Err(format!(
                "Could not open account transfer. {}",
                detail.chars().take(1200).collect::<String>()
            ))
        }
    }
}

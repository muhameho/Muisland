param([switch]$Apply)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Security
function Read-ProtectedJson([string]$Path) {
    $plain = [Security.Cryptography.ProtectedData]::Unprotect([IO.File]::ReadAllBytes($Path), $null, [Security.Cryptography.DataProtectionScope]::CurrentUser)
    try { return [Text.Encoding]::UTF8.GetString($plain) | ConvertFrom-Json }
    finally { [Array]::Clear($plain, 0, $plain.Length) }
}
function Write-ProtectedJson([string]$Path, $Value) {
    $plain = [Text.Encoding]::UTF8.GetBytes(($Value | ConvertTo-Json -Depth 100 -Compress))
    try { $sealed = [Security.Cryptography.ProtectedData]::Protect($plain, $null, [Security.Cryptography.DataProtectionScope]::CurrentUser) }
    finally { [Array]::Clear($plain, 0, $plain.Length) }
    [IO.File]::WriteAllBytes("$Path.repair", $sealed)
    Move-Item -LiteralPath "$Path.repair" -Destination $Path -Force
}
$sourceRoot = Join-Path $env:LOCALAPPDATA 'ClaudeIsland'
$usersRoot = Join-Path $env:LOCALAPPDATA 'MuIslandUsers'
$active = Read-ProtectedJson (Join-Path $usersRoot 'active.bin')
if ($active.project -ne 'muisland-3ddb8' -or $active.uid -notmatch '^[A-Za-z0-9_-]{16,128}$') { throw 'Unexpected active profile.' }
$uidHex = ([BitConverter]::ToString([Text.Encoding]::UTF8.GetBytes($active.uid))).Replace('-', '').ToLowerInvariant()
$targetRoot = [IO.Path]::GetFullPath((Join-Path $usersRoot "muisland-3ddb8\$uidHex"))
if (-not $targetRoot.StartsWith([IO.Path]::GetFullPath($usersRoot) + '\', [StringComparison]::OrdinalIgnoreCase)) { throw 'Profile is outside MuIslandUsers.' }
$localSettingsPath = Join-Path $sourceRoot 'muisland-settings.bin'
$targetSettingsPath = Join-Path $targetRoot 'muisland-settings.bin'
$localSettings = Read-ProtectedJson $localSettingsPath
$targetSettings = Read-ProtectedJson $targetSettingsPath
$copies = @()
foreach ($provider in @('accounts', 'codex_accounts')) {
    if (@($localSettings.$provider).Count -ne @($targetSettings.$provider).Count) { throw 'Lists differ; automatic recovery is not applicable.' }
    foreach ($card in $localSettings.$provider) {
        $matches = @($targetSettings.$provider | Where-Object { $_.slot -eq $card.slot -and $_.name -eq $card.name })
        if ($matches.Count -ne 1 -or $matches[0].sync_id -notmatch '^[a-fA-F0-9]{32}$') { throw 'Lists differ; automatic recovery is not applicable.' }
        if ($card.slot -lt 1 -or $card.slot -gt 64) { throw 'Invalid slot.' }
        $relative = if ($provider -eq 'accounts') { "account-$($card.slot)" } else { "codex\account-$($card.slot).bin" }
        $from = Join-Path $sourceRoot $relative
        $to = Join-Path $targetRoot $relative
        if (-not (Test-Path -LiteralPath $from)) { throw 'An original saved sign-in is missing.' }
        if (Test-Path -LiteralPath $to) { throw 'Destination has sign-in data; refusing to overwrite it.' }
        $copies += [PSCustomObject]@{ From = $from; To = $to; Relative = $relative }
        $card | Add-Member -NotePropertyName sync_id -NotePropertyValue $matches[0].sync_id -Force
    }
}
if (-not $Apply) { Write-Output "Validated $($copies.Count) saved sign-ins. No files changed."; return }
$running = @(Get-Process Muisland* -ErrorAction SilentlyContinue | Where-Object { $_.Path -like 'D:\Muisland\*' })
if ($running.Count) { throw 'Close MuIsland before applying recovery.' }
$backupRoot = Join-Path $usersRoot ("recovery-before-local-signins-" + [DateTime]::Now.ToString('yyyyMMdd-HHmmss-ffff'))
New-Item -ItemType Directory -Path (Join-Path $backupRoot 'local'), (Join-Path $backupRoot 'signed-in') | Out-Null
Copy-Item -LiteralPath $localSettingsPath -Destination (Join-Path $backupRoot 'local\muisland-settings.bin')
Copy-Item -LiteralPath $targetSettingsPath -Destination (Join-Path $backupRoot 'signed-in\muisland-settings.bin')
foreach ($entry in $copies) {
    $backupPath = Join-Path (Join-Path $backupRoot 'local') $entry.Relative
    New-Item -ItemType Directory -Path (Split-Path -Parent $backupPath) -Force | Out-Null
    Copy-Item -LiteralPath $entry.From -Destination $backupPath -Recurse
}
foreach ($entry in $copies) {
    New-Item -ItemType Directory -Path (Split-Path -Parent $entry.To) -Force | Out-Null
    Copy-Item -LiteralPath $entry.From -Destination $entry.To -Recurse
    $sourceFiles = if (Test-Path -LiteralPath $entry.From -PathType Container) { @(Get-ChildItem -LiteralPath $entry.From -File -Recurse) } else { @(Get-Item -LiteralPath $entry.From) }
    foreach ($file in $sourceFiles) {
        $destinationFile = if ($file.FullName -eq $entry.From) { $entry.To } else { Join-Path $entry.To $file.FullName.Substring($entry.From.Length + 1) }
        if ((Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash -ne (Get-FileHash -LiteralPath $destinationFile -Algorithm SHA256).Hash) { throw 'Encrypted sign-in copy does not match its original.' }
    }
}
Write-ProtectedJson $localSettingsPath $localSettings
$targetSettings.cloud_sessions_stamp = ''
$targetSettings.cloud_sessions_at = 0
Write-ProtectedJson $targetSettingsPath $targetSettings
foreach ($entry in $copies) {
    if (-not (Test-Path -LiteralPath $entry.To)) { throw 'Recovery verification failed.' }
}
Write-Output "Restored $($copies.Count) encrypted sign-ins. Original files retained. Backup: $backupRoot"

#requires -Version 5.1
<#
.SYNOPSIS
Transfers saved Claude and Codex accounts between Windows computers.
.EXAMPLE
.\transfer-accounts.ps1 -Export -Path .\accounts.muisland
.EXAMPLE
.\transfer-accounts.ps1 -Import -Path .\accounts.muisland
#>
[CmdletBinding(DefaultParameterSetName = 'Export')]
param(
    [Parameter(Mandatory, ParameterSetName = 'Export')][switch]$Export,
    [Parameter(Mandatory, ParameterSetName = 'Import')][switch]$Import,
    [Parameter(Mandatory, ParameterSetName = 'GuiExport')][switch]$GuiExport,
    [Parameter(Mandatory, ParameterSetName = 'GuiImport')][switch]$GuiImport,
    [Parameter(Mandatory, ParameterSetName = 'Recover')][switch]$RecoverOnly,
    [Parameter(Mandatory, ParameterSetName = 'Export')]
    [Parameter(Mandatory, ParameterSetName = 'Import')][string]$Path,
    [int]$OwnerPid = 0,
    [long]$OwnerWindow = 0,
    [string]$StorePath,
    [switch]$Hosted,
    [ValidateSet(0, 1)][int]$Language = 0
)

$ErrorActionPreference = 'Stop'
if (-not ('MuislandTransfer' -as [type])) {
    $compiler = @{ Path = (Join-Path $PSScriptRoot 'scripts\AccountTransfer.cs') }
    if ($PSVersionTable.PSEdition -eq 'Desktop') {
        $compiler.ReferencedAssemblies = @('System.dll', 'System.Core.dll', 'System.Security.dll')
    } else {
        # The explicit SHA-256 constructor also runs on Windows PowerShell 5.1.
        $compiler.CompilerOptions = '/nowarn:SYSLIB0060'
    }
    Add-Type @compiler
}

function Read-JsonBytes([byte[]]$Bytes) {
    try { [Text.Encoding]::UTF8.GetString($Bytes) | ConvertFrom-Json }
    catch { throw 'Account metadata is not valid JSON.' }
}
function Get-JsonBytes($Value) {
    ,([Text.Encoding]::UTF8.GetBytes((ConvertTo-Json -InputObject $Value -Depth 80 -Compress)))
}
function Set-Field($Object, [string]$Name, $Value) {
    $Object | Add-Member -MemberType NoteProperty -Name $Name -Value $Value -Force
}
function Assert-Ordinary([string]$Item) {
    $entry = Get-Item -LiteralPath $Item -Force
    if ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw "Links and junctions cannot be transferred: $Item"
    }
}
function Get-StoreFiles([string]$Directory) {
    Assert-Ordinary $Directory
    foreach ($entry in Get-ChildItem -LiteralPath $Directory -Force) {
        Assert-Ordinary $entry.FullName
        if ($entry.PSIsContainer) { Get-StoreFiles $entry.FullName } else { $entry }
    }
}
function New-PrivateDirectory([string]$Directory) {
    [void][IO.Directory]::CreateDirectory($Directory)
    $acl = New-Object Security.AccessControl.DirectorySecurity
    $acl.SetAccessRuleProtection($true, $false)
    foreach ($sid in @([Security.Principal.WindowsIdentity]::GetCurrent().User,
        (New-Object Security.Principal.SecurityIdentifier 'S-1-5-18'))) {
        $rule = New-Object Security.AccessControl.FileSystemAccessRule($sid, 'FullControl',
            'ContainerInherit, ObjectInherit', 'None', 'Allow')
        $acl.AddAccessRule($rule)
    }
    Set-Acl -LiteralPath $Directory -AclObject $acl
}
function Remove-TransferDirectory([string]$Directory, [string]$Parent) {
    $resolved = [IO.Path]::GetFullPath($Directory)
    $expectedParent = [IO.Path]::GetFullPath($Parent).TrimEnd('\')
    if ([IO.Path]::GetDirectoryName($resolved) -ne $expectedParent -or
        [IO.Path]::GetFileName($resolved) -notmatch '^\.muisland-(cookies|stage)-[0-9a-f]{32}$') {
        throw 'Invalid transfer cleanup path.'
    }
    if (Test-Path -LiteralPath $resolved) { Remove-Item -LiteralPath $resolved -Recurse -Force }
}
function Assert-Closed {
    if (Get-Process -Name Muisland -ErrorAction SilentlyContinue | Where-Object { $_.Id -ne $OwnerPid }) {
        throw 'Exit Muisland using Quit in its tray menu, then run the transfer again.'
    }
}
function Read-Settings([string]$Store) {
    $file = Join-Path $Store 'muisland-settings.bin'
    if (Test-Path -LiteralPath $file) {
        return Read-JsonBytes ([MuislandTransfer]::Unprotect([IO.File]::ReadAllBytes($file)))
    }
    [pscustomobject]@{ version = 4; provider = 0; accounts = @(); codex_accounts = @() }
}
function Get-Identity([string]$Provider, $Files) {
    $authName = if ($Provider -eq 'claude') { 'auth.json' } else { 'codex.json' }
    if (-not $Files.ContainsKey($authName)) { throw 'Account has no saved authentication.' }
    $auth = Read-JsonBytes $Files[$authName]
    $id = if ($Provider -eq 'claude') { $auth.lastKnownAccountUuid } else { $auth.tokens.account_id }
    if ($id -isnot [string] -or [string]::IsNullOrWhiteSpace($id)) {
        throw 'Account has no supported identity. Save it again on the original computer.'
    }
    $id
}
function Test-AuthPath([string]$Relative) {
    if ($Relative -match '[\\:]' -or $Relative.StartsWith('/') -or $Relative.Contains('//')) { return $false }
    foreach ($part in $Relative.Split('/')) {
        if ($part -in @('', '.', '..') -or $part.EndsWith('.') -or $part.EndsWith(' ') -or
            $part.IndexOfAny([IO.Path]::GetInvalidFileNameChars()) -ge 0 -or
            $part -match '^(CON|PRN|AUX|NUL|COM[0-9]|LPT[0-9])(\.|$)') { return $false }
    }
    $root = $Relative.Split('/')[0]
    if ($Relative.Contains('/')) { return $root -in @('Network', 'Local Storage', 'Session Storage') }
    $root -in @('auth.json', 'cli.bin', 'Local State', 'Cookies', 'Cookies-wal', 'Cookies-shm', 'Cookies-journal')
}
function Read-ClaudeFiles([string]$Directory) {
    $files = New-Object 'Collections.Generic.Dictionary[string,byte[]]' ([StringComparer]::OrdinalIgnoreCase)
    foreach ($file in Get-StoreFiles $Directory) {
        $relative = $file.FullName.Substring($Directory.TrimEnd('\').Length + 1).Replace('\', '/')
        if (Test-AuthPath $relative) {
            $files.Add($relative, [MuislandTransfer]::Unprotect([IO.File]::ReadAllBytes($file.FullName)))
        }
    }
    $packPath = Join-Path $Directory 'session-pack.bin'
    if (Test-Path -LiteralPath $packPath) {
        $plain = [MuislandTransfer]::Unprotect([IO.File]::ReadAllBytes($packPath))
        try { $packed = Read-JsonBytes $plain } finally { [Array]::Clear($plain, 0, $plain.Length) }
        $total = 0L
        $properties = @($packed.PSObject.Properties)
        if ($properties.Count -gt 10000) { throw 'Invalid saved session archive.' }
        foreach ($property in $properties) {
            $relative = $property.Name
            if (-not (Test-AuthPath $relative) -or $relative.Split('/')[0] -notin @('Local State', 'Network', 'Local Storage', 'Session Storage', 'Cookies', 'Cookies-wal', 'Cookies-shm', 'Cookies-journal')) { throw 'Invalid saved session path.' }
            $bytes = [byte[]]$property.Value
            $total += $bytes.Length
            if ($total -gt 67108864) { throw 'Saved session is too large.' }
            $files[$relative] = $bytes
        }
    }
    ,$files
}
function Convert-ChromiumKey($Files, [bool]$Importing, [string]$PortableKey) {
    if (-not $Files.ContainsKey('Local State')) {
        if ($PortableKey) { throw 'Missing Local State for the transferred encryption key.' }
        return $null
    }
    $localState = Read-JsonBytes $Files['Local State']
    if ($localState.os_crypt.app_bound_encrypted_key) {
        throw 'This Claude profile uses app-bound encryption, which this transfer format cannot migrate.'
    }
    $encoded = $localState.os_crypt.encrypted_key
    if (-not $encoded) {
        if ($PortableKey) { throw 'Missing Chromium encryption key.' }
        return $null
    }
    $wrapped = [Convert]::FromBase64String($encoded)
    if ($wrapped.Length -le 5 -or [Text.Encoding]::ASCII.GetString($wrapped, 0, 5) -ne 'DPAPI') {
        throw 'Unsupported Chromium encryption key protection.'
    }
    if (-not $Importing) {
        $key = [MuislandTransfer]::Unprotect($wrapped[5..($wrapped.Length - 1)])
        try { return [Convert]::ToBase64String($key) } finally { [Array]::Clear($key, 0, $key.Length) }
    }
    if (-not $PortableKey) { throw 'The archive is missing its portable Chromium key.' }
    $key = [Convert]::FromBase64String($PortableKey)
    try {
        if ($key.Length -ne 32) { throw 'Invalid Chromium encryption key.' }
        $newWrapped = [byte[]]([Text.Encoding]::ASCII.GetBytes('DPAPI') + [MuislandTransfer]::Protect($key))
        Set-Field $localState.os_crypt 'encrypted_key' ([Convert]::ToBase64String($newWrapped))
        $Files['Local State'] = Get-JsonBytes $localState
    } finally { [Array]::Clear($key, 0, $key.Length) }
}
function Convert-CookieFiles($Files, [bool]$Importing, $LegacyCookies) {
    $result = @()
    $tempParent = [IO.Path]::GetTempPath()
    $temp = Join-Path $tempParent ('.muisland-cookies-' + [Guid]::NewGuid().ToString('N'))
    try {
        New-PrivateDirectory $temp
        foreach ($relative in @('Cookies', 'Network/Cookies')) {
            if (-not $Files.ContainsKey($relative)) { continue }
            $dbPath = Join-Path $temp $relative
            [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dbPath))
            [IO.File]::WriteAllBytes($dbPath, $Files[$relative])
            foreach ($suffix in @('-wal', '-journal')) {
                if ($Files.ContainsKey($relative + $suffix)) {
                    [IO.File]::WriteAllBytes($dbPath + $suffix, $Files[$relative + $suffix])
                }
            }
            $db = New-Object MuislandTransfer+Cookies($dbPath)
            try {
                if ($Importing) {
                    foreach ($entry in @($LegacyCookies | Where-Object { $_.path -eq $relative })) {
                        $plain = [Convert]::FromBase64String($entry.value)
                        try { $db.Reprotect([long]$entry.row, $plain) } finally { [Array]::Clear($plain, 0, $plain.Length) }
                    }
                } else {
                    foreach ($entry in $db.Legacy().GetEnumerator()) {
                        $result += [pscustomobject]@{ path = $relative; row = $entry.Key; value = [Convert]::ToBase64String($entry.Value) }
                        [Array]::Clear($entry.Value, 0, $entry.Value.Length)
                    }
                    if ($db.UsesAes -and (-not $Files.ContainsKey('Local State') -or
                        -not (Read-JsonBytes $Files['Local State']).os_crypt.encrypted_key)) {
                        throw 'AES-encrypted cookies are missing their Local State encryption key. Save this account again on the original computer.'
                    }
                }
                $db.Checkpoint()
            } finally { $db.Dispose() }
            $Files[$relative] = [IO.File]::ReadAllBytes($dbPath)
            foreach ($suffix in @('-wal', '-shm', '-journal')) { [void]$Files.Remove($relative + $suffix) }
        }
        $result
    } finally { Remove-TransferDirectory $temp $tempParent }
}
function Get-ExportChoices([string]$Store) {
    $settings = Read-Settings $Store
    foreach ($provider in @('claude', 'codex')) {
        $rows = if ($provider -eq 'claude') { @($settings.accounts) } else { @($settings.codex_accounts) }
        foreach ($row in $rows) {
            if ($null -eq $row) { continue }
            $slot = [int]$row.slot
            if ($slot -lt 1 -or $slot -gt 64) { throw 'Invalid saved account slot.' }
            $file = if ($provider -eq 'claude') { Join-Path $Store "account-$slot\auth.json" } else { Join-Path $Store "codex\account-$slot.bin" }
            if (Test-Path -LiteralPath $file) {
                [pscustomobject]@{ Provider = $provider; Slot = $slot; Name = $row.name; Key = "${provider}:$slot" }
            }
        }
    }
}
function Export-Accounts([string]$Store, [string]$Destination, [Security.SecureString]$Password, [string[]]$Selection = $null) {
    if ($Password.Length -lt 8) { throw 'Use a password of at least 8 characters.' }
    if (Test-Path -LiteralPath $Destination) { throw 'The destination already exists. Choose a new filename.' }
    if ($null -ne $Selection -and $Selection.Count -eq 0) { throw 'Select at least one account.' }
    $settings = Read-Settings $Store
    $records = @()
    $total = 0L
    foreach ($provider in @('claude', 'codex')) {
        $rows = if ($provider -eq 'claude') { @($settings.accounts) } else { @($settings.codex_accounts) }
        foreach ($row in $rows) {
            if ($null -eq $row) { continue }
            $slot = [int]$row.slot
            if ($slot -lt 1 -or $slot -gt 64) { throw 'Invalid saved account slot.' }
            if ($null -ne $Selection -and "${provider}:$slot" -cnotin $Selection) { continue }
            $snapshot = if ($provider -eq 'claude') { Join-Path $Store "account-$slot" } else { Join-Path $Store "codex\account-$slot.bin" }
            $auth = if ($provider -eq 'claude') { Join-Path $snapshot 'auth.json' } else { $snapshot }
            if (-not (Test-Path -LiteralPath $auth)) { continue }
            $files = if ($provider -eq 'claude') { Read-ClaudeFiles $snapshot } else {
                Assert-Ordinary $snapshot
                $map = New-Object 'Collections.Generic.Dictionary[string,byte[]]' ([StringComparer]::OrdinalIgnoreCase)
                $map.Add('codex.json', [MuislandTransfer]::Unprotect([IO.File]::ReadAllBytes($snapshot)))
                $map
            }
            try {
                $identity = Get-Identity $provider $files
                $key = $null
                $legacy = @()
                if ($provider -eq 'claude') {
                    $key = Convert-ChromiumKey $files $false $null
                    $legacy = @(Convert-CookieFiles $files $false @())
                }
                $entries = @()
                foreach ($entry in $files.GetEnumerator()) {
                    $total += $entry.Value.Length
                    if ($total -gt [MuislandTransfer]::Limit / 2) { throw 'Saved accounts exceed the transfer size limit.' }
                    $entries += [pscustomobject]@{ path = $entry.Key; data = [Convert]::ToBase64String($entry.Value) }
                }
                $records += [pscustomobject]@{ provider = $provider; name = $row.name; identity = $identity; key = $key; legacyCookies = $legacy; files = $entries }
            } finally { foreach ($bytes in $files.Values) { [Array]::Clear($bytes, 0, $bytes.Length) } }
        }
    }
    if ($records.Count -eq 0) { throw 'No saved accounts were found on this computer.' }
    if ($null -ne $Selection -and $records.Count -ne @($Selection | Select-Object -Unique).Count) {
        throw 'A selected account is no longer saved. Open the export window again.'
    }
    $plain = Get-JsonBytes ([pscustomobject]@{ version = 1; accounts = $records })
    try { $sealed = [MuislandTransfer]::Seal($plain, $Password) } finally { [Array]::Clear($plain, 0, $plain.Length) }
    $partial = $Destination + '.' + [Guid]::NewGuid().ToString('N') + '.partial'
    try {
        [MuislandTransfer]::WriteNew($partial, $sealed)
        [IO.File]::Move($partial, $Destination)
    } finally {
        if (Test-Path -LiteralPath $partial) { Remove-Item -LiteralPath $partial }
    }
    $records.Count
}
function Start-TransferOperation(
    [string]$BackendScript, [string]$Store, [string]$ArchivePath,
    [Security.SecureString]$Password, [bool]$Exporting, [string[]]$Selection, [int]$OwnerProcess
) {
    $shell = [PowerShell]::Create()
    $worker = {
        param($backend, $storeRoot, $archivePath, $password, $exporting, $selection, $owner)
        . $backend -Export -Path ignored -OwnerPid $owner
        if ($exporting) { Export-Accounts $storeRoot $archivePath $password $selection }
        else { Import-Accounts $storeRoot $archivePath $password }
    }
    $null = $shell.AddScript($worker.ToString()).AddArgument($BackendScript).AddArgument($Store).
        AddArgument($ArchivePath).AddArgument($Password).AddArgument($Exporting).AddArgument($Selection).AddArgument($OwnerProcess)
    try { [pscustomobject]@{ Shell = $shell; Task = $shell.BeginInvoke() } }
    catch { $shell.Dispose(); throw }
}
function Recover-Transfer([string]$Store) {
    $journal = $Store + '.transfer-journal.json'
    if (-not (Test-Path -LiteralPath $journal)) { return }
    $saved = Read-JsonBytes ([IO.File]::ReadAllBytes($journal))
    $parent = [IO.Path]::GetDirectoryName($Store)
    if ($saved.stage -notmatch '^\.muisland-stage-[0-9a-f]{32}$' -or
        $saved.backup -notmatch '^ClaudeIsland\.before-import-[0-9a-f]{32}$') { throw 'Invalid transfer recovery journal.' }
    $stage = Join-Path $parent $saved.stage
    $backup = Join-Path $parent $saved.backup
    if (-not (Test-Path -LiteralPath $Store) -and (Test-Path -LiteralPath $backup)) {
        [IO.Directory]::Move($backup, $Store)
    }
    Remove-TransferDirectory $stage $parent
    Remove-Item -LiteralPath $journal
}
function Import-Accounts([string]$Store, [string]$Source, [Security.SecureString]$Password) {
    $length = (Get-Item -LiteralPath $Source).Length
    if ($length -gt [MuislandTransfer]::Limit) { throw 'Transfer file is too large.' }
    $plain = [MuislandTransfer]::Open([IO.File]::ReadAllBytes($Source), $Password)
    try { $archive = Read-JsonBytes $plain } finally { [Array]::Clear($plain, 0, $plain.Length) }
    if ($archive.version -ne 1 -or @($archive.accounts).Count -lt 1 -or @($archive.accounts).Count -gt 128) {
        throw 'Unsupported Muisland account archive.'
    }
    Recover-Transfer $Store
    $parent = [IO.Path]::GetDirectoryName($Store)
    $token = [Guid]::NewGuid().ToString('N')
    $stage = Join-Path $parent ('.muisland-stage-' + $token)
    $backup = Join-Path $parent ('ClaudeIsland.before-import-' + $token)
    $journal = $Store + '.transfer-journal.json'
    $added = 0
    try {
        New-PrivateDirectory $stage
        if (Test-Path -LiteralPath $Store) {
            # Walk first so copying cannot follow a junction out of the store.
            [void]@(Get-StoreFiles $Store)
            Get-ChildItem -LiteralPath $Store -Force | Copy-Item -Destination $stage -Recurse -Force
        }
        try { $settings = Read-Settings $stage } catch {
            Write-Warning 'Existing settings cannot be decrypted. Imported accounts will be rebuilt, and the original store will be kept as a backup.'
            $settings = [pscustomobject]@{ version = 4; provider = 0; accounts = @(); codex_accounts = @() }
        }
        $seen = New-Object 'Collections.Generic.HashSet[string]' ([StringComparer]::Ordinal)
        foreach ($record in $archive.accounts) {
            if ($record.provider -notin @('claude', 'codex') -or $record.name -isnot [string] -or
                [string]::IsNullOrWhiteSpace($record.name) -or
                [regex]::Matches($record.name, '[\uD800-\uDBFF][\uDC00-\uDFFF]|[^\uD800-\uDFFF]').Count -gt 32 -or
                $record.name -match '\p{Cc}') {
                throw 'Invalid account metadata.'
            }
            $files = New-Object 'Collections.Generic.Dictionary[string,byte[]]' ([StringComparer]::OrdinalIgnoreCase)
            try {
                foreach ($entry in @($record.files)) {
                    if ($entry.path -isnot [string] -or
                        ($record.provider -eq 'claude' -and -not (Test-AuthPath $entry.path)) -or
                        ($record.provider -eq 'codex' -and $entry.path -cne 'codex.json') -or $files.ContainsKey($entry.path)) {
                        throw 'Invalid or duplicate path in transfer file.'
                    }
                    $files.Add($entry.path, [Convert]::FromBase64String($entry.data))
                }
                $identity = Get-Identity $record.provider $files
                if ($identity -cne $record.identity -or -not $seen.Add($record.provider + ':' + $identity)) {
                    throw 'Invalid or duplicate account identity in transfer file.'
                }
                $field = if ($record.provider -eq 'claude') { 'accounts' } else { 'codex_accounts' }
                $rows = @($settings.$field | Where-Object { $null -ne $_ })
                $exists = $false
                foreach ($row in $rows) {
                    $existingPath = if ($record.provider -eq 'claude') { Join-Path $stage "account-$($row.slot)\auth.json" } else { Join-Path $stage "codex\account-$($row.slot).bin" }
                    if (-not (Test-Path -LiteralPath $existingPath)) { continue }
                    try {
                        $existing = Read-JsonBytes ([MuislandTransfer]::Unprotect([IO.File]::ReadAllBytes($existingPath)))
                        $existingId = if ($record.provider -eq 'claude') { $existing.lastKnownAccountUuid } else { $existing.tokens.account_id }
                        if ($existingId -ceq $identity) { $exists = $true; break }
                    } catch { continue }
                }
                if ($exists) { continue }
                $slot = 0
                foreach ($candidate in 1..64) {
                    $candidatePath = if ($record.provider -eq 'claude') { Join-Path $stage "account-$candidate" } else { Join-Path $stage "codex\account-$candidate.bin" }
                    if ($candidate -notin @($rows.slot) -and -not (Test-Path -LiteralPath $candidatePath)) { $slot = $candidate; break }
                }
                if ($slot -eq 0 -or $rows.Count -ge 64) { throw 'No free account slots. Import was cancelled.' }
                if ($record.provider -eq 'claude') {
                    $null = Convert-ChromiumKey $files $true $record.key
                    $null = Convert-CookieFiles $files $true @($record.legacyCookies)
                    foreach ($entry in $files.GetEnumerator()) {
                        $dest = Join-Path $stage ("account-$slot/" + $entry.Key)
                        [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dest))
                        [MuislandTransfer]::WriteNew($dest, [MuislandTransfer]::Protect($entry.Value))
                    }
                } else {
                    $dest = Join-Path $stage "codex\account-$slot.bin"
                    [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dest))
                    [MuislandTransfer]::WriteNew($dest, [MuislandTransfer]::Protect($files['codex.json']))
                }
                Set-Field $settings $field @($rows + [pscustomobject]@{ slot = $slot; name = $record.name; usage = $null })
                $added++
            } finally { foreach ($bytes in $files.Values) { [Array]::Clear($bytes, 0, $bytes.Length) } }
        }
        if ($added -eq 0) { return [pscustomobject]@{ Added = 0; Backup = $null } }
        $settingsPath = Join-Path $stage 'muisland-settings.bin'
        if (Test-Path -LiteralPath $settingsPath) { Remove-Item -LiteralPath $settingsPath }
        [MuislandTransfer]::WriteNew($settingsPath, [MuislandTransfer]::Protect((Get-JsonBytes $settings)))
        Assert-Closed
        [MuislandTransfer]::WriteNew($journal, (Get-JsonBytes ([pscustomobject]@{
            stage = [IO.Path]::GetFileName($stage); backup = [IO.Path]::GetFileName($backup)
        })))
        try {
            if (Test-Path -LiteralPath $Store) { [IO.Directory]::Move($Store, $backup) }
            [IO.Directory]::Move($stage, $Store)
        } catch {
            if (-not (Test-Path -LiteralPath $Store) -and (Test-Path -LiteralPath $backup)) {
                [IO.Directory]::Move($backup, $Store)
            }
            throw
        }
        Remove-Item -LiteralPath $journal
        [pscustomobject]@{ Added = $added; Backup = if (Test-Path -LiteralPath $backup) { $backup } else { $null } }
    } finally { Remove-TransferDirectory $stage $parent }
}

# Dot-sourcing loads the functions for the synthetic transfer tests.
if ($MyInvocation.InvocationName -eq '.') { return }
$mutex = New-Object Threading.Mutex($false, 'Local\MuislandAccountTransfer')
$locked = $false
try {
    try { $locked = $mutex.WaitOne(0) } catch [Threading.AbandonedMutexException] { $locked = $true }
    if (-not $locked) { throw 'Another account transfer is already running.' }
    Assert-Closed
    $store = if ($StorePath) { [IO.Path]::GetFullPath($StorePath) } else { Join-Path $env:LOCALAPPDATA 'ClaudeIsland' }
    if ($RecoverOnly) { Recover-Transfer $store; return }
    if ($GuiExport -or $GuiImport) {
        Recover-Transfer $store
        . (Join-Path $PSScriptRoot 'scripts\AccountTransferGui.ps1')
        $finished = Show-TransferDialog $store ([bool]$GuiExport) $OwnerWindow $OwnerPid $Language $PSCommandPath
        if ($Hosted) { return $finished }
        if ($finished) { exit 0 } else { exit 2 }
    }
    $archivePath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Path)
    if ($Export) {
        Recover-Transfer $store
        Write-Host 'Export on the original computer where these saved accounts still work.'
        $password = Read-Host 'Choose a transfer password (at least 8 characters)' -AsSecureString
        if ($password.Length -lt 8) { throw 'Use a password of at least 8 characters.' }
        $confirm = Read-Host 'Confirm transfer password' -AsSecureString
        try { if (-not [MuislandTransfer]::SamePassword($password, $confirm)) { throw 'Passwords do not match.' } }
        finally { $confirm.Dispose() }
        $count = Export-Accounts $store $archivePath $password
        Write-Host "Exported $count accounts to $archivePath"
    } else {
        $password = Read-Host 'Transfer password' -AsSecureString
        $result = Import-Accounts $store $archivePath $password
        Write-Host "Imported $($result.Added) accounts. Accounts already saved here were skipped."
        if ($result.Backup) { Write-Host "Previous store kept at $($result.Backup)" }
        Write-Host 'Open Muisland and select the imported account.'
    }
} catch {
    throw ('Account transfer failed. ' + $_.Exception.Message)
} finally {
    if ($password) { $password.Dispose() }
    if ($locked) { $mutex.ReleaseMutex() }
    $mutex.Dispose()
}

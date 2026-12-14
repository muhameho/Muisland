# Synthetic accounts only. Run with Windows PowerShell 5.1 or PowerShell 7.
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '..\transfer-accounts.ps1') -Export -Path ignored
# These stores are isolated fixtures and cannot be opened by the running app.
function Assert-Closed {}

function Assert($Condition, [string]$Message) {
    if (-not $Condition) { throw $Message }
}
function Expect-Failure([scriptblock]$Action, [string]$Message) {
    $failed = $false
    try { & $Action } catch { $failed = $true }
    Assert $failed $Message
}
function Write-Protected([string]$File, [byte[]]$Bytes) {
    [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($File))
    [IO.File]::WriteAllBytes($File, [MuislandTransfer]::Protect($Bytes))
}
function Read-SharedBytes([string]$File) {
    $inputFile = New-Object IO.FileStream($File, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::ReadWrite)
    $output = New-Object IO.MemoryStream
    try { $inputFile.CopyTo($output); ,$output.ToArray() } finally { $inputFile.Dispose(); $output.Dispose() }
}

Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class TransferCookieFixture {
    [DllImport("winsqlite3.dll", CallingConvention=CallingConvention.Cdecl)]
    static extern int sqlite3_open_v2(byte[] path, out IntPtr db, int flags, IntPtr vfs);
    [DllImport("winsqlite3.dll", CallingConvention=CallingConvention.Cdecl)]
    static extern int sqlite3_exec(IntPtr db, byte[] sql, IntPtr callback, IntPtr arg, IntPtr error);
    [DllImport("winsqlite3.dll", CallingConvention=CallingConvention.Cdecl)]
    static extern int sqlite3_close(IntPtr db);
    public static void Create(string path, byte[] legacy) {
        IntPtr db;
        if (sqlite3_open_v2(Encoding.UTF8.GetBytes(path+"\0"),out db,6,IntPtr.Zero)!=0)
            throw new Exception("Fixture open failed");
        try {
            string hex=BitConverter.ToString(legacy).Replace("-","");
            string sql="CREATE TABLE cookies(encrypted_value BLOB); INSERT INTO cookies VALUES(X'"+hex+"'); INSERT INTO cookies VALUES(X'763130010203');";
            if (sqlite3_exec(db,Encoding.UTF8.GetBytes(sql+"\0"),IntPtr.Zero,IntPtr.Zero,IntPtr.Zero)!=0)
                throw new Exception("Fixture write failed");
        } finally { sqlite3_close(db); }
    }
    public static IntPtr AddWal(string path, byte[] legacy) {
        IntPtr db;
        if (sqlite3_open_v2(Encoding.UTF8.GetBytes(path+"\0"),out db,2,IntPtr.Zero)!=0)
            throw new Exception("WAL fixture open failed");
        string hex=BitConverter.ToString(legacy).Replace("-","");
        string sql="PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; INSERT INTO cookies VALUES(X'"+hex+"');";
        if (sqlite3_exec(db,Encoding.UTF8.GetBytes(sql+"\0"),IntPtr.Zero,IntPtr.Zero,IntPtr.Zero)!=0) {
            sqlite3_close(db);
            throw new Exception("WAL fixture write failed");
        }
        return db;
    }
    public static void Close(IntPtr db) { sqlite3_close(db); }
}
'@

$root = Join-Path (Split-Path $PSScriptRoot -Parent) ('target\transfer-test-' + [Guid]::NewGuid().ToString('N'))
$source = Join-Path $root 'source\ClaudeIsland'
$target = Join-Path $root 'target\ClaudeIsland'
$password = ConvertTo-SecureString 'synthetic-test-password-only' -AsPlainText -Force
$wrong = ConvertTo-SecureString 'incorrect-synthetic-password' -AsPlainText -Force
try {
    New-PrivateDirectory $root
    $key = [byte[]](1..32)
    $wrapped = [byte[]]([Text.Encoding]::ASCII.GetBytes('DPAPI') + [MuislandTransfer]::Protect($key))
    $state = [pscustomobject]@{ os_crypt = [pscustomobject]@{ encrypted_key = [Convert]::ToBase64String($wrapped) } }
    $auth = [pscustomobject]@{ lastKnownAccountUuid = 'claude-test-1'; 'oauth:tokenCacheV2' = 'synthetic-encrypted-cache' }
    Write-Protected (Join-Path $source 'account-1\auth.json') (Get-JsonBytes $auth)
    Write-Protected (Join-Path $source 'account-1\Local State') (Get-JsonBytes $state)
    Write-Protected (Join-Path $source 'account-1\cli.bin') (Get-JsonBytes @{ claudeAiOauth = @{ accessToken = 'synthetic-cli-token' }; oauthAccount = @{ accountUuid = 'claude-test-1' } })
    $cookie = Join-Path $root 'Cookies'
    $legacy = [Text.Encoding]::UTF8.GetBytes('synthetic-legacy-cookie')
    [TransferCookieFixture]::Create($cookie, [MuislandTransfer]::Protect($legacy))
    $walCookie = [Text.Encoding]::UTF8.GetBytes('synthetic-wal-cookie')
    $walHandle = [TransferCookieFixture]::AddWal($cookie, [MuislandTransfer]::Protect($walCookie))
    try {
        Write-Protected (Join-Path $source 'account-1\Network\Cookies') (Read-SharedBytes $cookie)
        Write-Protected (Join-Path $source 'account-1\Network\Cookies-wal') (Read-SharedBytes ($cookie + '-wal'))
    } finally { [TransferCookieFixture]::Close($walHandle) }
    Write-Protected (Join-Path $source 'codex\account-3.bin') (Get-JsonBytes @{ tokens = @{ account_id = 'codex-test-3'; access_token = 'synthetic-codex-token' } })
    Write-Protected (Join-Path $source 'muisland-settings.bin') (Get-JsonBytes @{
        version = 4; provider = 1; accounts = @(@{ slot = 1; name = 'Personal' });
        codex_accounts = @(@{ slot = 3; name = 'Work' })
    })
    $sourceHash = (Get-FileHash -LiteralPath (Join-Path $source 'account-1\Network\Cookies')).Hash
    # Exercise a packed profile while the cookie fixture below also verifies
    # that export never modifies the original encrypted cookie file.
    $packedFiles = @{}
    foreach ($relative in @('Local State', 'Network/Cookies', 'Network/Cookies-wal')) {
        $protectedPath = Join-Path $source ('account-1\' + $relative.Replace('/', '\'))
        if (Test-Path -LiteralPath $protectedPath) {
            $packedFiles[$relative] = [MuislandTransfer]::Unprotect([IO.File]::ReadAllBytes($protectedPath))
        }
    }
    Write-Protected (Join-Path $source 'account-1\session-pack.bin') (Get-JsonBytes $packedFiles)
    Remove-Item -LiteralPath (Join-Path $source 'account-1\Local State')
    $archive = Join-Path $root 'accounts.muisland'
    Assert ((Export-Accounts $source $archive $password) -eq 2) 'Both providers must export.'
    $choices = @(Get-ExportChoices $source)
    Assert ($choices.Count -eq 2 -and $choices[0].Key -eq 'claude:1' -and $choices[1].Key -eq 'codex:3') 'Selection list mixes provider slots.'
    $singleArchive = Join-Path $root 'one-account.muisland'
    Assert ((Export-Accounts $source $singleArchive $password @('codex:3')) -eq 1) 'Single-account selection exported extra accounts.'
    $singlePlain = [MuislandTransfer]::Open([IO.File]::ReadAllBytes($singleArchive), $password)
    $single = Read-JsonBytes $singlePlain
    Assert (@($single.accounts).Count -eq 1 -and $single.accounts[0].provider -eq 'codex') 'Single-account archive contains the wrong account.'
    $subsetArchive = Join-Path $root 'selected-accounts.muisland'
    Assert ((Export-Accounts $source $subsetArchive $password @('claude:1', 'codex:3')) -eq 2) 'Multi-account selection failed.'
    Expect-Failure { Export-Accounts $source (Join-Path $root 'empty.muisland') $password @() } 'Empty selection must be rejected.'
    Expect-Failure { Export-Accounts $source (Join-Path $root 'missing.muisland') $password @('claude:63') } 'Unavailable selection must be rejected.'
    Assert ((Get-FileHash -LiteralPath (Join-Path $source 'account-1\Network\Cookies')).Hash -eq $sourceHash) 'Export changed the saved source.'
    $archiveBytes = [IO.File]::ReadAllBytes($archive)
    Assert (-not [Text.Encoding]::UTF8.GetString($archiveBytes).Contains('synthetic-codex-token')) 'Credentials leaked into the sealed file.'
    Expect-Failure { Export-Accounts $source $archive $password } 'Export must not overwrite an existing file.'
    Expect-Failure { Import-Accounts $target $archive $wrong } 'Wrong password must fail.'
    Assert (-not (Test-Path -LiteralPath $target)) 'Wrong password created a destination store.'
    $tampered = [byte[]]$archiveBytes.Clone()
    $tampered[70] = $tampered[70] -bxor 1
    Expect-Failure { [MuislandTransfer]::Open($tampered, $password) } 'Tampering must be authenticated.'

    Write-Protected (Join-Path $target 'account-1\auth.json') (Get-JsonBytes @{ lastKnownAccountUuid = 'existing-account' })
    Write-Protected (Join-Path $target 'muisland-settings.bin') (Get-JsonBytes @{
        version = 4; provider = 0; theme = 7; accounts = @(@{ slot = 1; name = 'Existing' }); codex_accounts = @()
    })
    [IO.File]::WriteAllText((Join-Path $target 'keep.txt'), 'existing unrelated store data')
    $result = Import-Accounts $target $archive $password
    Assert ($result.Added -eq 2) 'Both providers must import.'
    Assert (Test-Path -LiteralPath (Join-Path $result.Backup 'account-1\auth.json')) 'Original store backup missing.'
    Assert ([IO.File]::ReadAllText((Join-Path $target 'keep.txt')) -eq 'existing unrelated store data') 'Existing store content lost.'
    $settings = Read-Settings $target
    Assert ($settings.theme -eq 7 -and @($settings.accounts).Count -eq 2 -and @($settings.codex_accounts).Count -eq 1) 'Merge lost settings or accounts.'
    Assert ($settings.accounts[1].slot -eq 2) 'Existing slots must not be overwritten.'
    $newState = Read-JsonBytes ([MuislandTransfer]::Unprotect([IO.File]::ReadAllBytes((Join-Path $target 'account-2\Local State'))))
    Assert ($newState.os_crypt.encrypted_key -ne $state.os_crypt.encrypted_key) 'Chromium key was not rewrapped.'
    $newWrapped = [Convert]::FromBase64String($newState.os_crypt.encrypted_key)
    $newKey = [MuislandTransfer]::Unprotect($newWrapped[5..($newWrapped.Length - 1)])
    Assert ([Convert]::ToBase64String($newKey) -eq [Convert]::ToBase64String($key)) 'Chromium AES key changed.'
    $newCookie = Join-Path $root 'imported-Cookies'
    [IO.File]::WriteAllBytes($newCookie, [MuislandTransfer]::Unprotect([IO.File]::ReadAllBytes((Join-Path $target 'account-2\Network\Cookies'))))
    $db = New-Object MuislandTransfer+Cookies($newCookie)
    try {
        $restoredCookies = $db.Legacy()
        Assert ([Text.Encoding]::UTF8.GetString($restoredCookies[1]) -eq 'synthetic-legacy-cookie') 'Legacy cookie did not migrate.'
        Assert ([Text.Encoding]::UTF8.GetString($restoredCookies[3]) -eq 'synthetic-wal-cookie') 'Cookie from WAL was lost.'
        Assert $db.UsesAes 'AES cookie was lost.'
    }
    finally { $db.Dispose() }
    Assert ((Import-Accounts $target $archive $password).Added -eq 0) 'Repeated imports duplicated accounts.'
    $backgroundFile = Join-Path $root 'background-export.muisland'
    $operation = Start-TransferOperation (Join-Path $PSScriptRoot '..\transfer-accounts.ps1') $source $backgroundFile $password $true @('codex:3') 0
    try {
        $output = @($operation.Shell.EndInvoke($operation.Task))
        Assert (-not $operation.Shell.HadErrors -and $output[-1] -eq 1) 'The dialog background export failed.'
    } finally { $operation.Shell.Dispose() }
    $backgroundTarget = Join-Path $root 'background\ClaudeIsland'
    $operation = Start-TransferOperation (Join-Path $PSScriptRoot '..\transfer-accounts.ps1') $backgroundTarget $backgroundFile $password $false $null 0
    try {
        $output = @($operation.Shell.EndInvoke($operation.Task))
        Assert (-not $operation.Shell.HadErrors -and $output[-1].Added -eq 1) 'The dialog background import failed.'
    } finally { $operation.Shell.Dispose() }

    $plain = [MuislandTransfer]::Open($archiveBytes, $password)
    $bad = Read-JsonBytes $plain
    $bad.accounts[0].files[0].path = '../escape'
    $badFile = Join-Path $root 'bad.muisland'
    [IO.File]::WriteAllBytes($badFile, [MuislandTransfer]::Seal((Get-JsonBytes $bad), $password))
    $settingsHash = (Get-FileHash -LiteralPath (Join-Path $target 'muisland-settings.bin')).Hash
    Expect-Failure { Import-Accounts $target $badFile $password } 'Unsafe archive path accepted.'
    Assert ((Get-FileHash -LiteralPath (Join-Path $target 'muisland-settings.bin')).Hash -eq $settingsHash) 'Failed import changed destination.'
    foreach ($path in @('Network/../escape', 'Network/Cookies:stream', 'Network/CON', '/auth.json', 'Network\Cookies', 'Network/Cookies.')) {
        Assert (-not (Test-AuthPath $path)) "Unsafe path accepted: $path"
    }
    $token = [Guid]::NewGuid().ToString('N')
    $stage = Join-Path (Split-Path $target -Parent) ('.muisland-stage-' + $token)
    $backup = Join-Path (Split-Path $target -Parent) ('ClaudeIsland.before-import-' + $token)
    New-PrivateDirectory $stage
    [MuislandTransfer]::WriteNew(($target + '.transfer-journal.json'), (Get-JsonBytes @{
        stage = [IO.Path]::GetFileName($stage); backup = [IO.Path]::GetFileName($backup)
    }))
    [IO.Directory]::Move($target, $backup)
    Recover-Transfer $target
    Assert (Test-Path -LiteralPath (Join-Path $target 'muisland-settings.bin')) 'Interrupted commit did not recover.'
    Assert (-not (Test-Path -LiteralPath $stage)) 'Interrupted stage not cleaned up.'
    $corruptTarget = Join-Path $root 'corrupt\ClaudeIsland'
    [void][IO.Directory]::CreateDirectory($corruptTarget)
    [IO.File]::WriteAllText((Join-Path $corruptTarget 'muisland-settings.bin'), 'synthetic-unreadable-DPAPI')
    $rebuilt = Import-Accounts $corruptTarget $archive $password
    Assert ($rebuilt.Added -eq 2 -and (Test-Path -LiteralPath $rebuilt.Backup)) 'Unreadable destination was not rebuilt with backup.'
    Write-Host 'PASS: encryption, tamper rejection, both providers, nested keys, legacy/WAL cookies, merge, duplicate import, path validation, rollback recovery, unreadable destination.'
} finally {
    $password.Dispose()
    $wrong.Dispose()
    $resolved = [IO.Path]::GetFullPath($root)
    $expected = [IO.Path]::GetFullPath((Join-Path (Split-Path $PSScriptRoot -Parent) 'target'))
    if ([IO.Path]::GetDirectoryName($resolved) -ne $expected -or [IO.Path]::GetFileName($resolved) -notmatch '^transfer-test-[0-9a-f]{32}$') {
        throw 'Invalid fixture cleanup path.'
    }
    if (Test-Path -LiteralPath $resolved) { Remove-Item -LiteralPath $resolved -Recurse -Force }
}

function Show-TransferDialog(
    [string]$Store, [bool]$Exporting, [long]$OwnerWindow, [int]$OwnerProcess,
    [int]$UiLanguage, [string]$BackendScript
) {
    Add-Type -AssemblyName System.Windows.Forms
    Add-Type -AssemblyName System.Drawing
    [Windows.Forms.Application]::EnableVisualStyles()
    if (-not ('MuislandTransferOwner' -as [type])) {
        Add-Type -ReferencedAssemblies System.Windows.Forms -TypeDefinition @'
using System;
using System.Windows.Forms;
public sealed class MuislandTransferOwner : IWin32Window {
    public IntPtr Handle { get; private set; }
    public MuislandTransferOwner(long handle) { Handle = new IntPtr(handle); }
}
'@
    }
    $translations = Read-JsonBytes ([IO.File]::ReadAllBytes((Join-Path $PSScriptRoot 'AccountTransfer.ar.json')))
    function Transfer-Text([string]$Text) {
        if ($UiLanguage -eq 1 -and $translations.PSObject.Properties[$Text]) {
            return $translations.PSObject.Properties[$Text].Value
        }
        $Text
    }
    $form = New-Object Windows.Forms.Form
    $form.Text = 'Muisland - ' + (Transfer-Text $(if ($Exporting) { 'Export accounts' } else { 'Import accounts' }))
    $form.ClientSize = New-Object Drawing.Size(600, $(if ($Exporting) { 670 } else { 360 }))
    $form.Font = New-Object Drawing.Font('Segoe UI', 10)
    $form.FormBorderStyle = 'FixedDialog'
    $form.MaximizeBox = $false
    $form.MinimizeBox = $false
    $form.StartPosition = 'CenterScreen'
    $form.AutoScaleMode = 'Dpi'
    if ($UiLanguage -eq 1) { $form.RightToLeft = 'Yes'; $form.RightToLeftLayout = $true }
    function Add-TransferLabel([string]$Text, [int]$X, [int]$Y, [int]$Width, [int]$Height) {
        $control = New-Object Windows.Forms.Label
        $control.Text = Transfer-Text $Text
        $control.Location = New-Object Drawing.Point($X, $Y)
        $control.Size = New-Object Drawing.Size($Width, $Height)
        $form.Controls.Add($control)
        $control
    }
    function Add-TransferButton([string]$Text, [int]$X, [int]$Y, [int]$Width) {
        $control = New-Object Windows.Forms.Button
        $control.Text = Transfer-Text $Text
        $control.Location = New-Object Drawing.Point($X, $Y)
        $control.Size = New-Object Drawing.Size($Width, 34)
        $form.Controls.Add($control)
        $control
    }
    function Add-TransferInput([int]$Y, [bool]$Secret) {
        $control = New-Object Windows.Forms.TextBox
        $control.Location = New-Object Drawing.Point(20, $Y)
        $control.Size = New-Object Drawing.Size(560, 28)
        $control.UseSystemPasswordChar = $Secret
        $form.Controls.Add($control)
        $control
    }
    $description = if ($Exporting) {
        'Choose one account, several accounts, or all saved accounts. The file is encrypted with your password.'
    } else {
        'Existing accounts stay saved. New accounts are added, and accounts already saved here are skipped.'
    }
    $null = Add-TransferLabel $description 20 18 560 46
    $choices = $null
    $selectAll = $null
    $clearAll = $null
    $counter = $null
    if ($Exporting) {
        $selectAll = Add-TransferButton 'Select all' 20 64 120
        $clearAll = Add-TransferButton 'Clear selection' 150 64 140
        $counter = Add-TransferLabel '' 310 72 270 26
        $choices = New-Object Windows.Forms.ListView
        $choices.Location = New-Object Drawing.Point(20, 104)
        $choices.Size = New-Object Drawing.Size(560, 210)
        $choices.CheckBoxes = $true
        $choices.FullRowSelect = $true
        $choices.HideSelection = $false
        $choices.View = 'Details'
        $null = $choices.Columns.Add((Transfer-Text 'Account'), 365)
        $null = $choices.Columns.Add((Transfer-Text 'App'), 150)
        $form.Controls.Add($choices)
        foreach ($choice in @(Get-ExportChoices $Store)) {
            $item = New-Object Windows.Forms.ListViewItem([string]$choice.Name)
            $null = $item.SubItems.Add($(if ($choice.Provider -eq 'claude') { 'Claude' } else { 'Codex' }))
            $item.Tag = $choice.Key
            $item.Checked = $true
            $null = $choices.Items.Add($item)
        }
    }
    $fileY = if ($Exporting) { 328 } else { 78 }
    $null = Add-TransferLabel 'Transfer file' 20 $fileY 560 24
    $fileInput = Add-TransferInput ($fileY + 24) $false
    $fileInput.Width = 430
    $fileInput.ReadOnly = $true
    $browse = Add-TransferButton 'Browse...' 460 ($fileY + 21) 120
    $passwordY = $fileY + 64
    $null = Add-TransferLabel $(if ($Exporting) { 'Password (at least 8 characters)' } else { 'Transfer password' }) 20 $passwordY 560 24
    $passwordInput = Add-TransferInput ($passwordY + 24) $true
    $passwordInput.MaxLength = 1024
    $confirmInput = $null
    if ($Exporting) {
        $null = Add-TransferLabel 'Confirm password' 20 ($passwordY + 60) 560 24
        $confirmInput = Add-TransferInput ($passwordY + 84) $true
        $confirmInput.MaxLength = 1024
    }
    $showPassword = New-Object Windows.Forms.CheckBox
    $showPassword.Text = Transfer-Text 'Show password'
    $showPassword.Location = New-Object Drawing.Point(410, $passwordY)
    $showPassword.Size = New-Object Drawing.Size(170, 24)
    $showPassword.Add_CheckedChanged({
        $passwordInput.UseSystemPasswordChar = -not $showPassword.Checked
        if ($null -ne $confirmInput) { $confirmInput.UseSystemPasswordChar = -not $showPassword.Checked }
    })
    $form.Controls.Add($showPassword)
    $message = Add-TransferLabel '' 20 $(if ($Exporting) { 524 } else { 208 }) 560 84
    $buttonY = if ($Exporting) { 618 } else { 310 }
    $submit = Add-TransferButton $(if ($Exporting) { 'Export selected' } else { 'Import accounts' }) 390 $buttonY 190
    $cancel = Add-TransferButton 'Cancel' 270 $buttonY 110
    $form.AcceptButton = $submit
    $form.CancelButton = $cancel
    $ui = [pscustomobject]@{ Busy = $false; Success = $false; Task = $null; Shell = $null; Password = $null }
    function Update-TransferSelection {
        if ($Exporting) {
            $counter.Text = (Transfer-Text '{n} accounts selected').Replace('{n}', [string]$choices.CheckedItems.Count)
            $submit.Enabled = -not $ui.Busy -and $choices.CheckedItems.Count -gt 0
        }
    }
    if ($Exporting) {
        Update-TransferSelection
        $choices.Add_ItemChecked({ Update-TransferSelection })
        $selectAll.Add_Click({ foreach ($item in $choices.Items) { $item.Checked = $true } })
        $clearAll.Add_Click({ foreach ($item in $choices.Items) { $item.Checked = $false } })
    }
    $browse.Add_Click({
        $dialog = if ($Exporting) { New-Object Windows.Forms.SaveFileDialog } else { New-Object Windows.Forms.OpenFileDialog }
        try {
            $dialog.Filter = 'Muisland (*.muisland)|*.muisland'
            $dialog.DefaultExt = 'muisland'
            $dialog.AddExtension = $true
            if ($Exporting) { $dialog.FileName = 'accounts.muisland'; $dialog.OverwritePrompt = $false }
            if ($dialog.ShowDialog($form) -eq 'OK') { $fileInput.Text = $dialog.FileName }
        } finally { $dialog.Dispose() }
    })
    function Set-TransferBusy([bool]$Busy) {
        $ui.Busy = $Busy
        foreach ($control in @($browse, $fileInput, $passwordInput, $confirmInput, $choices, $selectAll, $clearAll, $submit, $cancel)) {
            if ($null -ne $control) { $control.Enabled = -not $Busy }
        }
        $form.UseWaitCursor = $Busy
        Update-TransferSelection
    }
    $timer = New-Object Windows.Forms.Timer
    $timer.Interval = 150
    $timer.Add_Tick({
        if ($null -eq $ui.Task -or -not $ui.Task.IsCompleted) { return }
        $timer.Stop()
        try {
            $output = @($ui.Shell.EndInvoke($ui.Task))
            if ($ui.Shell.HadErrors) { throw $ui.Shell.Streams.Error[0].Exception }
            $result = $output[-1]
            $ui.Success = $true
            $message.ForeColor = [Drawing.Color]::DarkGreen
            $message.Text = if ($Exporting) {
                (Transfer-Text 'Exported {n} accounts.').Replace('{n}', [string]$result)
            } else {
                (Transfer-Text 'Imported {n} new accounts. Existing accounts were kept.').Replace('{n}', [string]$result.Added)
            }
            if (-not $Exporting -and $result.Backup) {
                $message.Text += "`r`n" + (Transfer-Text 'Previous store backup:') + ' ' + $result.Backup
            }
            $ui.Busy = $false
            $form.UseWaitCursor = $false
            $cancel.Enabled = $true
            $cancel.Text = Transfer-Text 'Done'
            $form.AcceptButton = $cancel
        } catch {
            Set-TransferBusy $false
            $message.ForeColor = [Drawing.Color]::Firebrick
            $message.Text = Transfer-Text $_.Exception.GetBaseException().Message
        } finally {
            $ui.Task = $null
            $ui.Shell.Dispose()
            $ui.Shell = $null
            $ui.Password.Dispose()
            $ui.Password = $null
        }
    })
    $submit.Add_Click({
        $message.ForeColor = [Drawing.Color]::Firebrick
        if ([string]::IsNullOrWhiteSpace($fileInput.Text)) { $message.Text = Transfer-Text 'Choose a transfer file.'; return }
        if ($Exporting -and $choices.CheckedItems.Count -eq 0) { $message.Text = Transfer-Text 'Select at least one account.'; return }
        if ($Exporting -and $passwordInput.TextLength -lt 8) { $message.Text = Transfer-Text 'Use a password of at least 8 characters.'; return }
        if ($Exporting -and $passwordInput.Text -cne $confirmInput.Text) { $message.Text = Transfer-Text 'Passwords do not match.'; return }
        if (-not $Exporting -and $passwordInput.TextLength -eq 0) { $message.Text = Transfer-Text 'Enter the transfer password.'; return }
        $selection = if ($Exporting) { [string[]]@($choices.CheckedItems | ForEach-Object { $_.Tag }) } else { $null }
        $ui.Password = ConvertTo-SecureString $passwordInput.Text -AsPlainText -Force
        $passwordInput.Clear()
        if ($confirmInput) { $confirmInput.Clear() }
        Set-TransferBusy $true
        $message.ForeColor = [Drawing.Color]::DimGray
        $message.Text = Transfer-Text $(if ($Exporting) { 'Encrypting selected accounts...' } else { 'Importing accounts...' })
        try {
            $operation = Start-TransferOperation $BackendScript $Store $fileInput.Text $ui.Password $Exporting $selection $OwnerProcess
            $ui.Shell = $operation.Shell
            $ui.Task = $operation.Task
            $timer.Start()
        } catch {
            Set-TransferBusy $false
            $message.Text = $_.Exception.GetBaseException().Message
            if ($ui.Shell) { $ui.Shell.Dispose(); $ui.Shell = $null }
            $ui.Password.Dispose(); $ui.Password = $null
        }
    })
    $cancel.Add_Click({ if (-not $ui.Busy) { $form.Close() } })
    $form.Add_FormClosing({ param($sender, $eventArgs) if ($ui.Busy) { $eventArgs.Cancel = $true } })
    try {
        if ($OwnerWindow -ne 0) { $null = $form.ShowDialog((New-Object MuislandTransferOwner($OwnerWindow))) }
        else { $null = $form.ShowDialog() }
        $ui.Success
    } finally { $timer.Dispose(); $form.Dispose() }
}

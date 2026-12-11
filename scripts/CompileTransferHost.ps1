$ErrorActionPreference = 'Stop'
Add-Type -Path (Join-Path $PSScriptRoot 'AccountTransferHost.cs') `
    -ReferencedAssemblies @('System.dll', 'System.Core.dll', [System.Management.Automation.PowerShell].Assembly.Location) `
    -OutputAssembly (Join-Path $PSScriptRoot '..\MuislandTransfer.exe') `
    -OutputType WindowsApplication

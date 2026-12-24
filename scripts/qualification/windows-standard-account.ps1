# Runs windows-user.mjs as a standard account and adds what only an elevated
# observer can see: whether anything machine-wide changed.
param(
    [Parameter(Mandatory)] [string]$Artifacts,
    [Parameter(Mandatory)] [string]$Source,
    [Parameter(Mandatory)] [string]$Output
)
Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

function Read-MachineState {
    $uninstall = "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall", "HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall"
    Get-Service | ForEach-Object { "service $($_.Name)" }
    Get-ChildItem $env:ProgramFiles, ${env:ProgramFiles(x86)}, $env:ProgramData | ForEach-Object { "directory $($_.FullName)" }
    Get-ChildItem $uninstall | ForEach-Object { "installed program $($_.PSChildName)" }
}

$before = @(Read-MachineState)
& "$PSScriptRoot\as-standard-user.ps1" -Script windows-user.mjs -Artifacts $Artifacts -Source $Source -Output $Output
$added = @(Read-MachineState | Where-Object { $_ -notin $before })
"Machine-wide additions during the run: $(if ($added) { $added -join ', ' } else { 'none' })"
if ($added -match "kestral") { throw "Kestral changed machine-wide state: $added" }

$evidence = (Get-ChildItem $Output -Filter "windows-*.json").FullName
$record = Get-Content $evidence -Raw | ConvertFrom-Json
$record.checks += [pscustomobject]@{ name = "machine-wide services, program directories and installed-program entries added"; observed = $added }
$record | ConvertTo-Json -Depth 12 | Set-Content $evidence

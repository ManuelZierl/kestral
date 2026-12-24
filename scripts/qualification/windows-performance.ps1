# Runs windows-performance.mjs as a standard account. An elevated Kestral never
# opened the WebView2 DevTools endpoint on a hosted runner, and people do not run
# it elevated, while emptying the file cache needs this elevated shell.
param(
    [Parameter(Mandatory)] [string]$Artifacts,
    [Parameter(Mandatory)] [string]$Source,
    [Parameter(Mandatory)] [string]$Output
)
Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$cache = "$PSScriptRoot\drop-file-cache.ps1"
& "$PSScriptRoot\as-standard-user.ps1" -Script windows-performance.mjs -Artifacts $Artifacts -Source $Source -Output $Output -WhileRunning {
    param($directory)
    $request = "$directory\drop-file-cache.request"
    if (Test-Path $request) {
        & $cache
        Remove-Item $request
    }
}.GetNewClosure()

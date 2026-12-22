# Creates a real standard (non-administrator) local account on a disposable
# machine and runs windows-user.mjs as that account. Only this preparation is
# elevated; nothing it starts for the product is.
param(
    [Parameter(Mandatory)] [string]$Artifacts,
    [Parameter(Mandatory)] [string]$Source,
    [Parameter(Mandatory)] [string]$Output
)
Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$account = "kestral-standard"
$root = "C:\kestral-qualification"
$secret = [Convert]::ToBase64String([Security.Cryptography.RandomNumberGenerator]::GetBytes(24)) + "aA1!"
$password = ConvertTo-SecureString $secret -AsPlainText -Force
New-LocalUser -Name $account -Password $password -Description "Kestral qualification, standard user" | Out-Null
Add-LocalGroupMember -SID "S-1-5-32-545" -Member $account

New-Item -ItemType Directory "$root\scripts", "$root\artifacts", "$root\output" | Out-Null
Copy-Item "$PSScriptRoot\*" "$root\scripts"
Copy-Item "$Artifacts\*" "$root\artifacts"
# The driver's own Node runtime; Kestral uses the one in its package.
Copy-Item (Get-Command node).Source "$root\scripts\node.exe"
icacls "$root\output" /grant "${account}:(OI)(CI)M" | Out-Null

function Read-MachineState {
    $uninstall = "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall", "HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall"
    @(
        Get-Service | ForEach-Object { "service $($_.Name)" }
        Get-ChildItem $env:ProgramFiles, ${env:ProgramFiles(x86)}, $env:ProgramData | ForEach-Object { "directory $($_.FullName)" }
        Get-ChildItem $uninstall | ForEach-Object { "installed program $($_.PSChildName)" }
    )
}
$guard = Get-CimInstance -Namespace root/Microsoft/Windows/DeviceGuard -ClassName Win32_DeviceGuard -ErrorAction SilentlyContinue
$context = @{
    env = @{}
    source = $Source
    code_integrity_policy_enforcement = if ($guard) { $guard.UsermodeCodeIntegrityPolicyEnforcementStatus } else { "unavailable" }
}
foreach ($name in "GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT", "GITHUB_SERVER_URL", "GITHUB_REPOSITORY", "GITHUB_SHA", "QUALIFICATION_COMMIT", "ImageOS", "ImageVersion", "RUNNER_ARCH") {
    $context.env[$name] = [Environment]::GetEnvironmentVariable($name)
}
$context | ConvertTo-Json | Set-Content "$root\scripts\context.json"

$before = Read-MachineState
$credential = [pscredential]::new($account, $password)
# -UseNewEnvironment keeps the job's variables, including its token, away.
$process = Start-Process -FilePath "$root\scripts\node.exe" -Credential $credential -LoadUserProfile -UseNewEnvironment `
    -ArgumentList "$root\scripts\windows-user.mjs", "$root\artifacts", "$root\output" -WorkingDirectory "$root\output" `
    -RedirectStandardOutput "$root\output\stdout.log" -RedirectStandardError "$root\output\stderr.log" -PassThru -Wait
Get-Content "$root\output\stdout.log", "$root\output\stderr.log"

New-Item -ItemType Directory -Force $Output | Out-Null
Copy-Item "$root\output\*" $Output -Include "*.png", "windows-*.json"
$added = @(Read-MachineState | Where-Object { $_ -notin $before })
"Machine-wide additions during the run: $(if ($added) { $added -join ', ' } else { 'none' })"
if ($process.ExitCode -ne 0) { throw "standard-account qualification exited with $($process.ExitCode)" }
if ($added -match "kestral") { throw "Kestral changed machine-wide state: $added" }
$evidence = Get-ChildItem $Output -Filter "windows-*.json"
$record = Get-Content $evidence.FullName -Raw | ConvertFrom-Json
$record.checks += [pscustomobject]@{ name = "machine-wide services, program directories and installed-program entries added"; observed = $added }
$record | ConvertTo-Json -Depth 12 | Set-Content $evidence.FullName

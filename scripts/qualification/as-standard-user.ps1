# Runs one qualification script as a newly created standard (non-administrator)
# local account on a disposable machine. Only this preparation is elevated;
# nothing the script starts is.
param(
    # File name in this directory, called with an artifact and an output directory.
    [Parameter(Mandatory)] [string]$Script,
    [Parameter(Mandatory)] [string]$Artifacts,
    [Parameter(Mandatory)] [string]$Source,
    [Parameter(Mandatory)] [string]$Output,
    # Elevated work to repeat while the script runs. Receives its output directory.
    [scriptblock]$WhileRunning = {}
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

$guard = Get-CimInstance -Namespace root/Microsoft/Windows/DeviceGuard -ClassName Win32_DeviceGuard -ErrorAction SilentlyContinue
$context = @{
    env = @{}
    source = $Source
    code_integrity_policy_enforcement = if ($guard) { $guard.UsermodeCodeIntegrityPolicyEnforcementStatus } else { "unavailable" }
}
foreach ($name in "GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT", "GITHUB_SERVER_URL", "GITHUB_REPOSITORY", "GITHUB_SHA", "QUALIFICATION_COMMIT",
    "ImageOS", "ImageVersion", "RUNNER_ARCH", "RUNNER_ENVIRONMENT") {
    $context.env[$name] = [Environment]::GetEnvironmentVariable($name)
}
$context | ConvertTo-Json | Set-Content "$root\scripts\context.json"

# -UseNewEnvironment keeps the job's variables, including its token, away.
$process = Start-Process -FilePath "$root\scripts\node.exe" -Credential ([pscredential]::new($account, $password)) `
    -LoadUserProfile -UseNewEnvironment -ArgumentList "$root\scripts\$Script", "$root\artifacts", "$root\output" `
    -WorkingDirectory "$root\output" -RedirectStandardOutput "$root\output\stdout.log" -RedirectStandardError "$root\output\stderr.log" -PassThru
$null = $process.Handle # keeps ExitCode readable after the process is gone
while (-not $process.WaitForExit(200)) { & $WhileRunning "$root\output" }
Get-Content "$root\output\stdout.log", "$root\output\stderr.log"

New-Item -ItemType Directory -Force $Output | Out-Null
Copy-Item "$root\output\*" $Output -Include "*.png", "*.json"
if ($process.ExitCode -ne 0) { throw "$Script exited with $($process.ExitCode)" }

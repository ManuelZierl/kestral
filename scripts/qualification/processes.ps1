# Emits one JSON array of resource samples for a process and its descendants.
param([int]$RootId, [int]$Samples)
Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

function Read-Tree {
    $all = Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId, CreationDate, WorkingSetSize, KernelModeTime, UserModeTime
    $at = [Diagnostics.Stopwatch]::GetTimestamp() / [Diagnostics.Stopwatch]::Frequency
    $tree = @{}
    $root = $all | Where-Object ProcessId -eq $RootId
    if (-not $root) { throw "process $RootId is gone" }
    $queue = [Collections.Generic.Queue[object]]::new()
    $queue.Enqueue($root)
    while ($queue.Count) {
        $process = $queue.Dequeue()
        $tree[[int]$process.ProcessId] = $process
        # Windows reuses process IDs, so a child must also be younger.
        $all | Where-Object { $_.ParentProcessId -eq $process.ProcessId -and $_.CreationDate -ge $process.CreationDate -and -not $tree.ContainsKey([int]$_.ProcessId) } |
            ForEach-Object { $queue.Enqueue($_) }
    }
    @{ At = $at; Tree = $tree }
}

$previous = Read-Tree
$result = foreach ($index in 1..$Samples) {
    Start-Sleep -Milliseconds 1000
    $current = Read-Tree
    $ticks = 0
    $bytes = 0
    foreach ($id in $current.Tree.Keys) {
        $process = $current.Tree[$id]
        $bytes += $process.WorkingSetSize
        $ticks += $process.KernelModeTime + $process.UserModeTime
        if ($previous.Tree.ContainsKey($id)) {
            $ticks -= $previous.Tree[$id].KernelModeTime + $previous.Tree[$id].UserModeTime
        }
    }
    @{
        cpuPercent = 100 * $ticks / 1e7 / ($current.At - $previous.At)
        rssMiB = $bytes / 1MB
        processes = $current.Tree.Count
    }
    $previous = $current
}
ConvertTo-Json -Compress @($result)

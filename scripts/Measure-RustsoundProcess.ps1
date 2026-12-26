# Sample an already-running test process tree without launching it or reading its data.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateRange(1,2147483647)][int]$RootProcessId,
    [Parameter(Mandatory)][string]$CsvPath,
    [ValidateRange(4,7200)][int]$DurationSeconds = 60,
    [ValidateRange(1,60)][int]$IntervalSeconds = 2,
    [string]$Scenario = 'cold-idle',
    [switch]$SampleGpu,
    [switch]$SampleTcp
)
$ErrorActionPreference = 'Stop'
if (Test-Path -LiteralPath $CsvPath) { throw 'Refusing to overwrite an existing sample file.' }
$rootStart = (Get-Process -Id $RootProcessId).StartTime
$sampleClock = [Diagnostics.Stopwatch]::StartNew()
$next = 0.0
$lastTime = 0.0
$lastCpu = @{}
$logicalCpus = [Environment]::ProcessorCount
$script:rows = [Collections.Generic.List[object]]::new()

while ($sampleClock.Elapsed.TotalSeconds -le $DurationSeconds) {
    $root = Get-Process -Id $RootProcessId -ErrorAction SilentlyContinue
    if (-not $root -or $root.StartTime -ne $rootStart) { break }
    $now = $sampleClock.Elapsed.TotalSeconds
    $ids = [Collections.Generic.HashSet[int]]::new()
    [void]$ids.Add($RootProcessId)
    $processTree = @(Get-CimInstance Win32_Process -Property ProcessId,ParentProcessId,CreationDate)
    do {
        $added = $false
        foreach ($child in $processTree) {
            if ($child.CreationDate -ge $rootStart.AddSeconds(-1) -and $ids.Contains([int]$child.ParentProcessId)) {
                if ($ids.Add([int]$child.ProcessId)) { $added = $true }
            }
        }
    } while ($added)

    $processes = @(Get-Process -Id @($ids) -ErrorAction SilentlyContinue)
    $working = 0L; $private = 0L; $threads = 0; $handles = 0
    $newCpu = @{}; $cpuDelta = 0.0
    foreach ($process in $processes) {
        try {
            $processId = [int]$process.Id
            $working += $process.WorkingSet64
            $private += $process.PrivateMemorySize64
            $threads += $process.Threads.Count
            $handles += $process.HandleCount
            $key = "$processId/$($process.StartTime.Ticks)"
            $newCpu[$key] = $process.TotalProcessorTime.TotalSeconds
            if ($lastCpu.ContainsKey($key)) { $cpuDelta += [Math]::Max(0, $newCpu[$key] - $lastCpu[$key]) }
        } catch { <# A descendant may exit between enumeration and measurement. #> }
    }
    $cpuPercent = if ($rows.Count -gt 0 -and $now -gt $lastTime) {
        [Math]::Round(100.0*$cpuDelta/($now-$lastTime)/$logicalCpus,2)
    }
    $lastCpu = $newCpu; $lastTime = $now

    $gpu = $null
    if ($SampleGpu) {
        try {
            $engines = @{}
            Get-CimInstance -ClassName Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine | ForEach-Object {
                if ($_.Name -match '^pid_(\d+)_(.+)$' -and $ids.Contains([int]$Matches[1])) {
                    $engines[$Matches[2]] += [double]$_.UtilizationPercentage
                }
            }
            if ($engines.Count) { $gpu = ($engines.Values | Measure-Object -Maximum).Maximum }
        } catch { <# Driver or OS may not expose GPU counters. Leave missing, not zero. #> }
    }
    $tcp = $null
    if ($SampleTcp) {
        try {
            $tcp = @(Get-NetTCPConnection -State Established -ErrorAction Stop |
                Where-Object { $ids.Contains([int]$_.OwningProcess) }).Count
        } catch { <# System may hide TCP counters. Leave missing, not zero. #> }
    }

    $rows.Add([pscustomobject][ordered]@{
        scenario = $Scenario
        elapsed_seconds = [Math]::Round($now,2)
        processes = $processes.Count
        private_mib = [Math]::Round($private / 1MB,2)
        working_set_mib = [Math]::Round($working / 1MB,2)
        cpu_host_pct = $cpuPercent
        gpu_busiest_engine_pct = $gpu
        threads = $threads
        handles_all_types = $handles
        established_tcp = $tcp
    })
    $next += $IntervalSeconds
    if ($next -gt $DurationSeconds) { break }
    $remainingMs = [int][Math]::Max(0, ($next - $sampleClock.Elapsed.TotalSeconds) * 1000.0)
    if ($remainingMs) { Start-Sleep -Milliseconds $remainingMs }
}
if (-not $rows.Count) { throw 'No samples recorded.' }
$rows | Export-Csv -LiteralPath $CsvPath -Encoding utf8 -NoTypeInformation -NoClobber
$peak = $rows | Measure-Object private_mib -Maximum
$last = $rows[-1]
"Samples: $($rows.Count); private peak: $($peak.Maximum) MiB; final private: $($last.private_mib) MiB; final working set: $($last.working_set_mib) MiB"

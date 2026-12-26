# Compare two reviewed native Windows MCP executables under the job guard.
# Only initialize and list tools. Never connect to a user's app or send desktop input.
param(
    [Parameter(Mandatory)][string]$Before,
    [Parameter(Mandatory)][string]$After,
    [ValidateRange(1, 50)][int]$Pairs = 5
)
$ErrorActionPreference = 'Stop'
$script:lastExit = $null
$script:schema = $null

function Measure-VayunProxy([string]$Executable) {
    if ($script:lastExit) {
        while (($remaining = 30000 - $script:lastExit.ElapsedMilliseconds) -gt 0) {
            Start-Sleep -Milliseconds ($remaining + 1)
        }
    }
    $start = [Diagnostics.ProcessStartInfo]::new()
    $start.FileName = (Resolve-Path -LiteralPath $Executable).Path
    $start.WorkingDirectory = Split-Path -Parent $start.FileName
    $start.Arguments = '--mcp --tools drive'
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardInput = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $start.Environment.Clear()
    foreach ($name in 'WINDIR','SystemRoot','TEMP','TMP','PATH','USERPROFILE','LOCALAPPDATA','APPDATA','ProgramData','SystemDrive') {
        $value = [Environment]::GetEnvironmentVariable($name)
        if ($value) { $start.Environment[$name] = $value }
    }
    $start.Environment['VAYUN_MCP_FILE'] = Join-Path $env:TEMP ([guid]::NewGuid().ToString() + '.json')
    $timer = [Diagnostics.Stopwatch]::StartNew()
    $proxy = [Diagnostics.Process]::Start($start)
    try {
        $stderr = $proxy.StandardError.ReadToEndAsync()
        $writer = $proxy.StandardInput
        $reader = $proxy.StandardOutput
        $writer.WriteLine('{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"bench","version":"1"}}}')
        $line = $reader.ReadLineAsync()
        if (!$line.Wait(45000) -or $line.Result -notmatch 'serverInfo') { throw 'No initialize response' }
        $writer.WriteLine('{"jsonrpc":"2.0","method":"notifications/initialized"}')
        foreach ($id in 2..102) {
            $writer.WriteLine('{"jsonrpc":"2.0","id":' + $id + ',"method":"tools/list","params":{}}')
            $line = $reader.ReadLineAsync()
            if (!$line.Wait(10000) -or $line.Result -notmatch 'task_status') { throw "Invalid reply at $id" }
            if ($id -eq 2) {
                $startup = $timer.Elapsed.TotalMilliseconds
                $proxy.Refresh()
                $private = $proxy.PrivateMemorySize64 / 1MB
                $tools = ($line.Result | ConvertFrom-Json).result.tools
                $names = ($tools.name | Sort-Object) -join ','
                if ($names -ne 'act,begin,finish,observe,run_plan,stop,task_status') { throw 'Drive tools differ' }
                $shape = $tools | Sort-Object name | Select-Object name,inputSchema | ConvertTo-Json -Depth 40 -Compress
                if ($null -eq $script:schema) { $script:schema = $shape }
                if ($shape -ne $script:schema) { throw 'Drive input schema changed' }
                $timer.Restart()
            }
        }
        $timer.Stop()
        $writer.Close()
        if (!$proxy.WaitForExit(10000) -or $proxy.ExitCode -ne 0) { throw 'Unexpected proxy exit' }
        [pscustomobject]@{ReadyMs=$startup; PrivateMiB=$private; List100Ms=$timer.Elapsed.TotalMilliseconds}
    } finally {
        if (!$proxy.HasExited) { $proxy.Kill(); $proxy.WaitForExit() }
        $proxy.Dispose()
        $script:lastExit = [Diagnostics.Stopwatch]::StartNew()
    }
}

function Get-VayunMedian($Values) {
    $sorted = @($Values | Sort-Object)
    $mid = [int][math]::Floor($sorted.Count/2)
    if ($sorted.Count % 2) { return $sorted[$mid] }
    return ($sorted[$mid-1] + $sorted[$mid])/2
}

$results = @{Before=@(); After=@()}
$executables = @{Before=$Before; After=$After}
foreach ($index in 0..$Pairs) {
    $order = if ($index % 2) { 'Before','After' } else { 'After','Before' }
    foreach ($label in $order) {
        $row = Measure-VayunProxy $executables[$label]
        if ($index) { $results[$label] += $row } # discard the warm-up pair
    }
}
foreach ($metric in 'ReadyMs','PrivateMiB','List100Ms') {
    $old = Get-VayunMedian $results.Before.$metric
    $new = Get-VayunMedian $results.After.$metric
    [pscustomobject]@{Metric=$metric; Before=[math]::Round($old,2); After=[math]::Round($new,2);
        ChangePercent=[math]::Round(100*($new/$old-1),1)}
}

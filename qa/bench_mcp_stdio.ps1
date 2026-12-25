# Compare two local bridge directories using one packaged Windows Python.
# Only initialize and list tools. Never connect to a user's app or send desktop input.
param(
    [Parameter(Mandatory)][string]$Before,
    [Parameter(Mandatory)][string]$After,
    [string]$Python = "$PSScriptRoot/../build/runtime/python.exe",
    [ValidateRange(1, 50)][int]$Pairs = 5
)
$ErrorActionPreference = 'Stop'
$Python = (Resolve-Path -LiteralPath $Python).Path
$script:schema = $null

function Measure-VayunProxy([string]$Directory) {
    $start = [Diagnostics.ProcessStartInfo]::new()
    $start.FileName = $Python
    $start.WorkingDirectory = (Resolve-Path -LiteralPath $Directory).Path
    $start.Arguments = '-B -s -E -m openskydive_bridge.mcp_server --tools drive'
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
                if ($names -ne 'act,begin,finish,observe,stop,task_status') { throw 'Drive tools differ' }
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
    }
}

function Get-VayunMedian($Values) {
    $sorted = @($Values | Sort-Object)
    $mid = [int][math]::Floor($sorted.Count/2)
    if ($sorted.Count % 2) { return $sorted[$mid] }
    return ($sorted[$mid-1] + $sorted[$mid])/2
}

$results = @{Before=@(); After=@()}
$dirs = @{Before=$Before; After=$After}
foreach ($index in 0..$Pairs) {
    $order = if ($index % 2) { 'Before','After' } else { 'After','Before' }
    foreach ($label in $order) {
        $row = Measure-VayunProxy $dirs[$label]
        if ($index) { $results[$label] += $row } # discard the warm-up pair
    }
}
foreach ($metric in 'ReadyMs','PrivateMiB','List100Ms') {
    $old = Get-VayunMedian $results.Before.$metric
    $new = Get-VayunMedian $results.After.$metric
    [pscustomobject]@{Metric=$metric; Before=[math]::Round($old,2); After=[math]::Round($new,2);
        ChangePercent=[math]::Round(100*($new/$old-1),1)}
}

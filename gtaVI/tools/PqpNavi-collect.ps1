param(
    [Parameter(Mandatory)][ValidateSet('validate', 'dll', 'foxhound-cache', 'snapshot', 'summarize', 'watch')][string]$Mode,
    [string]$StopsIni,
    [string]$Path,
    [string]$CacheDir,
    [string]$Before,
    [string]$After,
    [string]$Engine,
    [string]$CloseLog
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Test-FiniteNumber {
    param([string]$Text)

    $value = 0.0
    $styles = [Globalization.NumberStyles]::Float
    $provider = [Globalization.CultureInfo]::InvariantCulture
    return [double]::TryParse($Text, $styles, $provider, [ref]$value) -and [double]::IsFinite($value)
}

function Read-KnownPipelineCount {
    param([string]$Directory)

    $path = Join-Path $Directory 'pipelines\known-pipelines.bin'
    if (-not (Test-Path -LiteralPath $path)) { return $null }
    try {
        $stream = [IO.File]::Open($path, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::ReadWrite)
        try {
            $keys = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
            $head = [byte[]]::new(4)
            while ($true) {
                $read = $stream.Read($head, 0, 4)
                if ($read -eq 0) { break }
                if ($read -ne 4) { return $null }
                $length = [BitConverter]::ToUInt32($head, 0)
                $remaining = $stream.Length - $stream.Position
                if ($length -lt 16 -or $length -gt $remaining -or $length -gt [int]::MaxValue) { return $null }
                $entry = [byte[]]::new([int]$length)
                $at = 0
                while ($at -lt $entry.Length) {
                    $read = $stream.Read($entry, $at, $entry.Length - $at)
                    if ($read -eq 0) { return $null }
                    $at += $read
                }
                [void]$keys.Add([Convert]::ToHexString($entry, 0, 16))
            }
            return $keys.Count
        }
        finally { $stream.Dispose() }
    }
    catch { return $null }
}

function Read-UsedPipelineCount {
    param([string]$Directory)

    $path = Join-Path $Directory 'pipelines\early-pipelines.txt'
    if (-not (Test-Path -LiteralPath $path)) { return $null }
    try {
        $keys = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
        foreach ($line in Get-Content -LiteralPath $path -ErrorAction Stop) {
            if (-not [string]::IsNullOrWhiteSpace($line)) { [void]$keys.Add($line.Trim()) }
        }
        return $keys.Count
    }
    catch { return $null }
}

function Read-Values {
    param([string]$Path)

    $values = @{}
    if (-not (Test-Path -LiteralPath $Path)) { return $values }
    foreach ($line in Get-Content -LiteralPath $Path -ErrorAction Stop) {
        $at = $line.IndexOf('=')
        if ($at -gt 0) { $values[$line.Substring(0, $at)] = $line.Substring($at + 1) }
    }
    return $values
}

function Test-EngineProcess {
    param($Process, [string]$Names, [string]$Directories)

    $wanted = @($Names -split ' ' | Where-Object { $_ })
    $dirs = @($Directories -split '\|' | Where-Object { $_ } | ForEach-Object {
        [IO.Path]::GetFullPath($_).TrimEnd('\') + '\'
    })
    $path = $Process.ExecutablePath
    return $wanted -contains $Process.Name -and $path -and @($dirs | Where-Object {
        $path.StartsWith($_, [StringComparison]::OrdinalIgnoreCase)
    }).Count -gt 0
}

switch ($Mode) {
    'foxhound-cache' {
        $resolved = $null
        $launcher = Join-Path $env:LOCALAPPDATA 'foxhound\launcher.ini'
        if (Test-Path -LiteralPath $launcher) {
            foreach ($line in Get-Content -LiteralPath $launcher -ErrorAction Stop) {
                if ($line -match '^\s*cache(?:_dir)?\s*=\s*(.*?)\s*$') {
                    $resolved = $Matches[1].Trim('"').Replace('\\', '\').Replace('\"', '"')
                }
            }
        }
        if (-not $resolved) { $resolved = Join-Path $env:LOCALAPPDATA 'victory\cache' }
        if (-not [IO.Path]::IsPathRooted($resolved)) {
            [Console]::Error.WriteLine('Foxhound cache path is relative and cannot be resolved safely.')
            exit 1
        }
        [IO.Path]::GetFullPath($resolved)
        exit 0
    }
    'dll' {
        if (-not (Test-Path -LiteralPath $Path)) {
            [Console]::Error.WriteLine("Missing connector: $Path")
            exit 1
        }
        try { $bytes = [IO.File]::ReadAllBytes($Path) }
        catch {
            [Console]::Error.WriteLine("Cannot read connector: $($_.Exception.Message)")
            exit 1
        }
        if ($bytes.Length -lt 64 -or $bytes[0] -ne 0x4D -or $bytes[1] -ne 0x5A) {
            [Console]::Error.WriteLine('Connector is not a PE file.')
            exit 1
        }
        $pe = [BitConverter]::ToInt32($bytes, 0x3C)
        if ($pe -lt 0 -or $pe + 6 -gt $bytes.Length -or
            $bytes[$pe] -ne 0x50 -or $bytes[$pe + 1] -ne 0x45 -or
            $bytes[$pe + 2] -ne 0 -or $bytes[$pe + 3] -ne 0) {
            [Console]::Error.WriteLine('Connector has no PE signature.')
            exit 1
        }
        $machine = [BitConverter]::ToUInt16($bytes, $pe + 4)
        if ($machine -ne 0x8664) {
            [Console]::Error.WriteLine("Connector is not x86_64. Machine=0x{0:X4}." -f $machine)
            exit 1
        }
        $text = [Text.Encoding]::ASCII.GetString($bytes)
        if ($text.IndexOf('PIPELINE SWEEP complete:', [StringComparison]::Ordinal) -lt 0) {
            [Console]::Error.WriteLine('Connector does not contain the pipeline sweep marker.')
            exit 1
        }
        'Connector guard passed: x86_64 with the pipeline sweep marker.'
        exit 0
    }
    'validate' {
        if (-not (Test-Path -LiteralPath $StopsIni)) {
            [Console]::Error.WriteLine("Missing stops file: $StopsIni")
            exit 1
        }
        $count = 0
        $number = 0
        $streamSeen = $false
        foreach ($raw in Get-Content -LiteralPath $StopsIni -ErrorAction Stop) {
            $number++
            $line = $raw.Trim()
            if (-not $line -or $line.StartsWith(';') -or $line.StartsWith('#')) { continue }
            $at = $line.IndexOf('=')
            if ($at -lt 0) {
                [Console]::Error.WriteLine("Line $number is not a pipeline setting.")
                exit 1
            }
            $key = $line.Substring(0, $at).Trim()
            $value = $line.Substring($at + 1).Trim()
            if ($key -ieq 'pipeline_stream_seconds') {
                if ($streamSeen) {
                    [Console]::Error.WriteLine("Line $number sets pipeline_stream_seconds more than once.")
                    exit 1
                }
                if (-not (Test-FiniteNumber $value)) {
                    [Console]::Error.WriteLine("Line $number has a non-finite stream dwell.")
                    exit 1
                }
                if ([double]::Parse($value, [Globalization.NumberStyles]::Float, [Globalization.CultureInfo]::InvariantCulture) -lt 0) {
                    [Console]::Error.WriteLine("Line $number needs a stream dwell of zero or more.")
                    exit 1
                }
                $streamSeen = $true
                continue
            }
            if ($key -ine 'pipeline_stop') {
                [Console]::Error.WriteLine("Line $number is not a pipeline_stop or pipeline_stream_seconds entry.")
                exit 1
            }
            $fields = @($value.Split(',') | ForEach-Object { $_.Trim() })
            if ($fields.Count -ne 5 -and $fields.Count -ne 6) {
                [Console]::Error.WriteLine("Line $number needs x,y,z,heading,seconds[,weather].")
                exit 1
            }
            foreach ($field in $fields[0..4]) {
                if (-not (Test-FiniteNumber $field)) {
                    [Console]::Error.WriteLine("Line $number has a non-finite number: $field")
                    exit 1
                }
            }
            if ([double]::Parse($fields[4], [Globalization.NumberStyles]::Float, [Globalization.CultureInfo]::InvariantCulture) -lt 0) {
                [Console]::Error.WriteLine("Line $number needs a dwell of zero or more.")
                exit 1
            }
            if ($fields.Count -eq 6 -and ($fields[5] -eq '' -or $fields[5] -notmatch '^[A-Za-z0-9_]+$')) {
                [Console]::Error.WriteLine("Line $number has an invalid weather name.")
                exit 1
            }
            $count++
        }
        if ($count -eq 0) {
            [Console]::Error.WriteLine('The stops file has no pipeline_stop entries.')
            exit 1
        }
        "Validated $count pipeline stops."
        exit 0
    }
    'snapshot' {
        $known = Read-KnownPipelineCount $CacheDir
        $used = Read-UsedPipelineCount $CacheDir
        $knownText = if ($null -eq $known) { 'unavailable' } else { [string]$known }
        $usedText = if ($null -eq $used) { 'unavailable' } else { [string]$used }
        "known=$knownText"
        "used=$usedText"
        "unix_ms=$([DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds())"
        exit 0
    }
    'summarize' {
        $beforeValues = Read-Values $Before
        $afterValues = Read-Values $After
        $wall = 'unavailable'
        if ($beforeValues.ContainsKey('unix_ms') -and $afterValues.ContainsKey('unix_ms')) {
            $startMs = 0L
            $endMs = 0L
            if ([long]::TryParse($beforeValues['unix_ms'], [ref]$startMs) -and
                [long]::TryParse($afterValues['unix_ms'], [ref]$endMs)) {
                $wall = [string][math]::Round(($endMs - $startMs) / 1000.0, 3)
            }
        }
        $close = 'external'
        $closeDetail = ''
        if ($CloseLog -and (Test-Path -LiteralPath $CloseLog)) {
            $closeResult = (Get-Content -LiteralPath $CloseLog -Raw -ErrorAction Stop).Trim()
            if ($closeResult -in @('auto', 'completion-observed')) { $close = 'auto' }
            elseif ($closeResult.StartsWith('error:')) { $close = 'error'; $closeDetail = $closeResult }
            elseif ($closeResult.StartsWith('manual-close-required:')) { $close = 'manual-close-required'; $closeDetail = $closeResult }
        }
        $knownBefore = if ($beforeValues.ContainsKey('known')) { $beforeValues['known'] } else { 'unavailable' }
        $usedBefore = if ($beforeValues.ContainsKey('used')) { $beforeValues['used'] } else { 'unavailable' }
        $knownAfter = if ($afterValues.ContainsKey('known')) { $afterValues['known'] } else { 'unavailable' }
        $usedAfter = if ($afterValues.ContainsKey('used')) { $afterValues['used'] } else { 'unavailable' }
        $line = "engine=$Engine cache=$CacheDir known_before=$knownBefore used_before=$usedBefore known_after=$knownAfter used_after=$usedAfter wall_seconds=$wall close=$close pso_flush=unobserved"
        if ($closeDetail) { $line += " close_detail=$closeDetail" }
        $line
        exit 0
    }
    'watch' {
        $pending = $env:PQPNAVI_COLLECT_PENDING
        $token = $env:PQPNAVI_COLLECT_TOKEN
        $log = $env:PQPNAVI_COLLECT_LOG
        $stop = $env:PQPNAVI_COLLECT_STOP
        $result = $env:PQPNAVI_COLLECT_RESULT
        $processNames = $env:PQPNAVI_COLLECT_PROCS
        $processDirs = $env:PQPNAVI_COLLECT_PROC_DIRS
        $rootText = $env:PQPNAVI_COLLECT_ROOT_PID
        if (-not $pending -or -not $token -or -not $log -or -not $stop -or -not $result -or
            -not $processNames -or -not $processDirs -or -not $rootText) {
            $message = 'The collection watcher is missing its run paths or root process.'
            if ($result) { [IO.File]::WriteAllText($result, 'error: ' + $message) }
            [Console]::Error.WriteLine($message)
            exit 1
        }
        $rootPid = 0
        if (-not [int]::TryParse($rootText, [ref]$rootPid)) {
            $message = 'The collection watcher has an invalid root process.'
            [IO.File]::WriteAllText($result, 'error: ' + $message)
            [Console]::Error.WriteLine($message)
            exit 1
        }
        $descendants = [Collections.Generic.HashSet[int]]::new()
        $tracked = @{}
        function Update-TrackedProcesses {
            foreach ($item in @(Get-CimInstance Win32_Process -ErrorAction Stop)) {
                $id = [int]$item.ProcessId
                $parent = [int]$item.ParentProcessId
                if ($id -eq $rootPid) { continue }
                if (-not $descendants.Contains($id) -and $parent -ne $rootPid -and -not $descendants.Contains($parent)) { continue }
                [void]$descendants.Add($id)
                if ($tracked.ContainsKey($id)) {
                    $old = $tracked[$id]
                    if ($item.ExecutablePath -and $item.CreationDate -eq $old.CreationDate) { $old.Path = $item.ExecutablePath }
                }
                elseif (Test-EngineProcess $item $processNames $processDirs) {
                    $tracked[$id] = [pscustomobject]@{
                        ProcessId = $id
                        Path = $item.ExecutablePath
                        CreationDate = $item.CreationDate
                    }
                }
            }
        }
        function Get-VerifiedTrackedProcesses {
            foreach ($item in @(Get-CimInstance Win32_Process -ErrorAction Stop)) {
                $id = [int]$item.ProcessId
                if (-not $tracked.ContainsKey($id)) { continue }
                $old = $tracked[$id]
                if ($item.ExecutablePath -and $item.ExecutablePath -ieq $old.Path -and $item.CreationDate -eq $old.CreationDate) {
                    $item
                }
            }
        }
        function Get-TrackedProcessesStillAlive {
            foreach ($item in @(Get-CimInstance Win32_Process -ErrorAction Stop)) {
                $id = [int]$item.ProcessId
                if (-not $tracked.ContainsKey($id)) { continue }
                if ($item.CreationDate -eq $tracked[$id].CreationDate) { $item }
            }
        }
        function Get-ScopedEngineProcesses {
            @(Get-CimInstance Win32_Process -ErrorAction Stop | Where-Object {
                Test-EngineProcess $_ $processNames $processDirs
            })
        }
        try {
            $nextTrack = [DateTime]::MinValue
            while ($true) {
                if ((Test-Path -LiteralPath $stop) -or -not (Test-Path -LiteralPath $pending)) { exit 0 }
                $mark = (Get-Content -LiteralPath $pending -Raw -ErrorAction Stop).Trim()
                if ($mark -ne $token) { exit 0 }
                $now = Get-Date
                if ($now -ge $nextTrack) {
                    Update-TrackedProcesses
                    $nextTrack = $now.AddMilliseconds(500)
                }
                if (Test-Path -LiteralPath $log) {
                    $complete = Select-String -LiteralPath $log -SimpleMatch 'PIPELINE SWEEP complete:' -Quiet -ErrorAction SilentlyContinue
                    if ($complete) {
                        Update-TrackedProcesses
                        $running = @(Get-VerifiedTrackedProcesses)
                        if ($running.Count -eq 0) {
                            $trackedAlive = @(Get-TrackedProcessesStillAlive)
                            $scoped = @(Get-ScopedEngineProcesses)
                            if ($trackedAlive.Count -gt 0) {
                                [IO.File]::WriteAllText($result, 'manual-close-required: a tracked engine process has an unreadable path; close it manually; PSO flush is unobserved.')
                            }
                            elseif ($scoped.Count -gt 0) {
                                [IO.File]::WriteAllText($result, 'manual-close-required: a scoped engine process was not tracked to this run; close it manually; PSO flush is unobserved.')
                            }
                            else {
                                [IO.File]::WriteAllText($result, 'completion-observed')
                            }
                            exit 0
                        }
                        foreach ($item in $running) {
                            $process = Get-Process -Id $item.ProcessId -ErrorAction SilentlyContinue
                            if ($process) { [void]$process.CloseMainWindow() }
                        }
                        $deadline = (Get-Date).AddSeconds(15)
                        while ((Get-Date) -lt $deadline) {
                            Update-TrackedProcesses
                            if (@(Get-TrackedProcessesStillAlive).Count -eq 0) { break }
                            Start-Sleep -Milliseconds 250
                        }
                        $remaining = @(Get-TrackedProcessesStillAlive)
                        if ($remaining.Count -gt 0) {
                            [IO.File]::WriteAllText($result, 'manual-close-required: close the tracked engine process manually; PSO flush is unobserved.')
                            exit 0
                        }
                        if (@(Get-ScopedEngineProcesses).Count -gt 0) {
                            [IO.File]::WriteAllText($result, 'manual-close-required: a scoped engine process was not tracked to this run; close it manually; PSO flush is unobserved.')
                            exit 0
                        }
                        [IO.File]::WriteAllText($result, 'auto')
                        exit 0
                    }
                }
                Start-Sleep -Milliseconds 250
            }
        }
        catch {
            [IO.File]::WriteAllText($result, 'error: ' + $_.Exception.Message)
            exit 1
        }
    }
}

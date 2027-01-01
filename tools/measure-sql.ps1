#Requires -Version 7.0
<#
.SYNOPSIS
Measures each SQL reader and a complete CLI query over the synthetic fixture.
.DESCRIPTION
Run from the repository root under tether with an already built release test
executable. The reader benchmark runs once per reader in a separate process.
Every polling sample reads the OS-reported peak working set, typically every
5 ms. The reported maximum can miss growth after the last successful sample.
CLI times include startup, scanning, SQLite and writing the redirected output.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [string]$TestExe,

    [string]$CliExe
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

if (-not $IsWindows) {
    throw 'This benchmark requires Windows.'
}

$repoRoot = (Get-Item -LiteralPath (Join-Path $PSScriptRoot '..')).FullName
$releaseRoot = Join-Path $repoRoot 'target/release'
$fixture = Join-Path $repoRoot 'tests/fixtures/dynamic'
$button = '창고 재고 확인'
$functionName = 'sql::evaluation::timing::benchmark'
$readers = @('legacy', 'tree-sitter')
$samples = 14
$warmups = 2
$utf8 = [Text.UTF8Encoding]::new($false, $true)
[Console]::OutputEncoding = $utf8

function Get-ReleaseExecutable {
    param([string]$Path)

    if (-not [IO.Path]::IsPathFullyQualified($Path)) {
        throw 'Use an absolute path to a locally built release executable.'
    }
    $file = Get-Item -LiteralPath $Path -Force
    $releasePrefix = $releaseRoot + [IO.Path]::DirectorySeparatorChar
    if ($file -isnot [IO.FileInfo] -or $file.Extension -ine '.exe' -or
        -not $file.FullName.StartsWith($releasePrefix, [StringComparison]::OrdinalIgnoreCase)) {
        throw 'The executable must be under this workspace''s target\release directory.'
    }
    $item = $file
    while ($item.FullName -ine $repoRoot) {
        if ($item.Attributes.HasFlag([IO.FileAttributes]::ReparsePoint)) {
            throw 'Use a release executable and directory without filesystem redirection.'
        }
        $item = if ($item -is [IO.FileInfo]) { $item.Directory } else { $item.Parent }
    }
    return $file.FullName
}

function Invoke-BenchmarkProcess {
    param(
        [string]$Executable,
        [string[]]$CommandArguments,
        [string]$Reader,
        [switch]$MeasurePeak
    )

    $startInfo = [Diagnostics.ProcessStartInfo]::new()
    $startInfo.FileName = $Executable
    $startInfo.WorkingDirectory = $repoRoot
    $startInfo.UseShellExecute = $false
    $startInfo.CreateNoWindow = $true
    $startInfo.RedirectStandardOutput = $true
    $startInfo.RedirectStandardError = $true
    $startInfo.StandardOutputEncoding = $utf8
    $startInfo.StandardErrorEncoding = $utf8
    if ($MeasurePeak) {
        $startInfo.Environment['DOMINOMAP_BENCH'] = $Reader
    }
    foreach ($argument in $CommandArguments) {
        $startInfo.ArgumentList.Add($argument)
    }

    $child = [Diagnostics.Process]::new()
    $child.StartInfo = $startInfo
    $started = $false
    $peakBytes = 0L
    $peakSamples = 0
    try {
        $timer = [Diagnostics.Stopwatch]::StartNew()
        $started = $child.Start()
        if (-not $started) {
            throw 'Could not start the release executable.'
        }
        $stdoutTask = $child.StandardOutput.ReadToEndAsync()
        $stderrTask = $child.StandardError.ReadToEndAsync()
        if ($MeasurePeak) {
            while (-not $child.HasExited) {
                $child.Refresh()
                try {
                    $peakBytes = [Math]::Max($peakBytes, $child.PeakWorkingSet64)
                    $peakSamples++
                } catch {
                    if (-not $child.HasExited) { throw }
                }
                if ($child.WaitForExit(5)) { break }
            }
        }
        $child.WaitForExit()
        $stdout = $stdoutTask.GetAwaiter().GetResult()
        $stderr = $stderrTask.GetAwaiter().GetResult()
        $timer.Stop()
        if ($child.ExitCode -ne 0) {
            throw "Benchmark child exited with code $($child.ExitCode).`n$stdout`n$stderr"
        }
        return [pscustomobject]@{
            Milliseconds = $timer.Elapsed.TotalMilliseconds
            Output = $stdout
            PeakMiB = $peakBytes / 1MB
            PeakSamples = $peakSamples
        }
    } finally {
        if ($started -and -not $child.HasExited) {
            $child.Kill($true)
            $child.WaitForExit()
        }
        $child.Dispose()
    }
}

function Invoke-SyntheticTrace {
    param([string]$Reader, [string]$Database)

    $result = Invoke-BenchmarkProcess -Executable $cliPath -CommandArguments @(
        'trace', $button, '--root', $fixture, '--db', $Database, '--sql-parser', $Reader, '--details'
    )
    if (-not $result.Output.Contains("dbo.LookupStock`tdbo.StockLive`tinferred`t")) {
        throw "The $Reader trace did not return the expected synthetic table edge."
    }
    return $result.Milliseconds
}

if (-not $CliExe) {
    $CliExe = Join-Path $releaseRoot 'dominomap.exe'
}
$testPath = Get-ReleaseExecutable -Path $TestExe
$cliPath = Get-ReleaseExecutable -Path $CliExe
$scratchName = 'dominomap-sql-bench-' + [Guid]::NewGuid().ToString('N')
$scratchPath = Join-Path $releaseRoot $scratchName
$scratch = New-Item -Path $scratchPath -ItemType Directory
try {
    foreach ($reader in $readers) {
        $timing = Invoke-BenchmarkProcess -Executable $testPath -Reader $reader -MeasurePeak -CommandArguments @(
            $functionName, '--exact', '--ignored', '--nocapture', '--test-threads=1'
        )
        if (-not $timing.Output.Contains('1 passed') -or -not $timing.Output.Contains('median over 14 samples')) {
            throw "The $reader test executable did not run the release benchmark."
        }
        if ($timing.PeakSamples -eq 0) {
            throw "No working-set sample was collected for $reader."
        }
        Write-Output $timing.Output.Trim()
        Write-Output ('{0} parser process peak working set {1:F2} MiB ({2} samples)' -f
            $reader, $timing.PeakMiB, $timing.PeakSamples)

        $database = Join-Path $scratch.FullName "$reader.sqlite3"
        $first = Invoke-SyntheticTrace -Reader $reader -Database $database
        for ($iteration = 0; $iteration -lt $warmups; $iteration++) {
            $null = Invoke-SyntheticTrace -Reader $reader -Database $database
        }
        $elapsed = [double[]]::new($samples)
        for ($iteration = 0; $iteration -lt $samples; $iteration++) {
            $elapsed[$iteration] = Invoke-SyntheticTrace -Reader $reader -Database $database
        }
        [Array]::Sort($elapsed)
        $middle = $samples -shr 1
        $median = ($elapsed[$middle - 1] + $elapsed[$middle]) / 2
        Write-Output ('{0} CLI fresh database {1:F3} ms, saved database median {2:F3} ms ({3} samples after {4} warmups)' -f
            $reader, $first, $median, $samples, $warmups)
    }
} finally {
    $cleanup = Get-Item -LiteralPath $scratchPath -Force
    if ($cleanup.FullName -ine (Join-Path $releaseRoot $scratchName) -or
        $cleanup.Parent.FullName -ine $releaseRoot -or
        $cleanup.Attributes.HasFlag([IO.FileAttributes]::ReparsePoint) -or
        $cleanup.Parent.Attributes.HasFlag([IO.FileAttributes]::ReparsePoint) -or
        $cleanup.Parent.Parent.Attributes.HasFlag([IO.FileAttributes]::ReparsePoint)) {
        throw 'The temporary benchmark directory changed. Inspect it before cleanup.'
    }
    foreach ($item in Get-ChildItem -LiteralPath $cleanup.FullName -Force) {
        if ($item -isnot [IO.FileInfo] -or
            $item.Attributes.HasFlag([IO.FileAttributes]::ReparsePoint) -or
            $item.Name -cnotmatch '^(legacy|tree-sitter)\.sqlite3(-journal|-shm|-wal)?$') {
            throw 'The temporary benchmark directory contains an unexpected entry.'
        }
        Remove-Item -LiteralPath $item.FullName
    }
    [IO.Directory]::Delete($cleanup.FullName)
}

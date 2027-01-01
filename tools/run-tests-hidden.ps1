param(
    [string]$Filter = "",
    [ValidateSet("bin", "lib", "all")]
    [string]$Target = "bin",
    [string]$Bin = "quire-gpui",
    [switch]$NoRun
)

# Run the headless tests in one hidden cargo process. Launching cargo.exe (a
# console app) directly from the GUI shell gives every invocation its own
# console window, which activates and steals focus from the running Quire
# window. The tests themselves use GPUI's headless TestPlatform; it is the
# cargo window that pops, not a test window.
# CreateNoWindow must stay true: with UseShellExecute=false, WindowStyle is
# ignored, so setting Hidden alone still gives cargo a visible console.
$ErrorActionPreference = "Stop"
$repoPath = (Resolve-Path -LiteralPath (Split-Path -Parent $PSScriptRoot)).Path
$cargoPath = (Get-Command cargo.exe -ErrorAction Stop).Source
$cargoArgs = @("test", "--offline")
if ($Target -eq "bin") {
    $cargoArgs += @("--bin", $Bin)
} elseif ($Target -eq "lib") {
    $cargoArgs += "--lib"
}
if ($Filter -ne "") {
    $cargoArgs += $Filter
}
if ($NoRun) {
    $cargoArgs += "--no-run"
}

$startInfo = New-Object System.Diagnostics.ProcessStartInfo
$startInfo.FileName = $cargoPath
$startInfo.Arguments = ($cargoArgs | ForEach-Object {
    if ($_ -match '[\s"]') {
        '"' + ($_ -replace '"', '\"') + '"'
    }
    else {
        $_
    }
}) -join ' '
$startInfo.WorkingDirectory = $repoPath
$startInfo.UseShellExecute = $false
$startInfo.CreateNoWindow = $true
$startInfo.WindowStyle = [System.Diagnostics.ProcessWindowStyle]::Hidden
$startInfo.RedirectStandardOutput = $true
$startInfo.RedirectStandardError = $true
$startInfo.StandardOutputEncoding = [System.Text.Encoding]::UTF8
$startInfo.StandardErrorEncoding = [System.Text.Encoding]::UTF8
# A test run must not inspect or modify the machine's firewall or trigger
# its UAC prompt. core::services::sync::firewall honours this marker.
$startInfo.EnvironmentVariables["QUIRE_TESTING"] = "1"

$process = New-Object System.Diagnostics.Process
$process.StartInfo = $startInfo
$exitCode = 1
try {
    if (-not $process.Start()) {
        throw "Could not start cargo.exe"
    }
    # Read both pipes while cargo runs: waiting first would deadlock once the
    # pipe buffer fills.
    $stdoutTask = $process.StandardOutput.ReadToEndAsync()
    $stderrTask = $process.StandardError.ReadToEndAsync()
    $process.WaitForExit()
    $stdoutText = $stdoutTask.Result
    $stderrText = $stderrTask.Result
    $exitCode = $process.ExitCode
    if ($stdoutText) {
        [Console]::Out.Write($stdoutText)
    }
    if ($stderrText) {
        [Console]::Error.Write($stderrText)
    }
}
finally {
    if ($process) {
        $process.Dispose()
    }
}
exit $exitCode

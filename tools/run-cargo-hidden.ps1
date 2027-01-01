param(
    [Parameter(Position = 0, ValueFromRemainingArguments = $true)]
    [string[]]$CargoArgs,
    [string]$WorkingDirectory = ""
)

# Run an arbitrary cargo subcommand without creating a console window.
# This is for validation/build commands (check, build, clippy, ...) that are
# not covered by the test-only wrapper. Tests still go through
# tools\run-tests-hidden.ps1, which also passes CreateNoWindow=true.
# Usage: run-cargo-hidden.ps1 [-WorkingDirectory PATH] <cargo-args...>
$ErrorActionPreference = "Stop"
if (-not $CargoArgs -or $CargoArgs.Count -eq 0) {
    throw "usage: run-cargo-hidden.ps1 <cargo-args...>"
}
$repoPath = (Resolve-Path -LiteralPath (Split-Path -Parent $PSScriptRoot)).Path
$workPath = if ($WorkingDirectory) {
    (Resolve-Path -LiteralPath $WorkingDirectory).Path
} else {
    $repoPath
}
$cargoPath = (Get-Command cargo.exe -ErrorAction Stop).Source

$startInfo = New-Object System.Diagnostics.ProcessStartInfo
$startInfo.FileName = $cargoPath
$startInfo.Arguments = ($CargoArgs | ForEach-Object {
    if ($_ -match '[\s"]') {
        '"' + ($_ -replace '"', '\"') + '"'
    }
    else {
        $_
    }
}) -join ' '
$startInfo.WorkingDirectory = $workPath
$startInfo.UseShellExecute = $false
# WindowStyle is ignored with UseShellExecute=false; this is the flag that
# actually keeps cargo (and its rustc/test children) from creating a console.
$startInfo.CreateNoWindow = $true
$startInfo.WindowStyle = [System.Diagnostics.ProcessWindowStyle]::Hidden
$startInfo.RedirectStandardOutput = $true
$startInfo.RedirectStandardError = $true
$startInfo.StandardOutputEncoding = [System.Text.Encoding]::UTF8
$startInfo.StandardErrorEncoding = [System.Text.Encoding]::UTF8

$process = New-Object System.Diagnostics.Process
$process.StartInfo = $startInfo
$exitCode = 1
try {
    if (-not $process.Start()) {
        throw "Could not start cargo.exe"
    }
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

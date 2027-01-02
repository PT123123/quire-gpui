# Deploy a release into the workshop: bump the patch, build the release exe,
# commit and push the bump, and put the build in
# C:\workshop\quire-gpui-<version>\quire-gpui-<version>.exe.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File install\deploy-workshop.ps1
#
# The workshop is the user's own drop zone, one folder per release, and this
# shell's folder is quire-gpui-<version> so it can tell this build from the
# Slint desktop's quire-desktop-<version> and from the Android shells' folders.
# The file inside carries the version the folder is named after.
#
# The steps are ordered so the folder holds an exe that says <version>:
#
#   1. Cargo.toml's [package] version patch +1, and the same patch in the
#      quire-gpui entry of Cargo.lock (a --locked build refuses a lockfile that
#      disagrees). Every other byte of both files is untouched.
#   2. `cargo build --release --locked`, because build.rs stamps the exe's
#      version resource from that key.
#   3. tools\verify-windows-manifest.ps1, so a broken PE fails here instead of
#      in the workshop folder.
#   4. The bump is committed (Cargo.toml and Cargo.lock, nothing else) and
#      pushed, so the folder can still say what it was built from.
#   5. The copy, last: a build or a push that failed leaves no folder behind
#      claiming a version that never landed.
#
# One rule for the text below: every character inside a Write-Output or a throw
# is ASCII. Windows PowerShell 5.1 reads a BOM-less script as ANSI — this file is
# UTF-8 like the rest of the repository — so a non-ASCII character in a *string
# literal* reaches the console as mojibake (this machine's codepage is GBK).
# Comments are free; messages are not, because the one place they are read is a
# deploy that went wrong.

$ErrorActionPreference = "Stop"
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$manifest = Join-Path $root 'Cargo.toml'
$lock = Join-Path $root 'Cargo.lock'

# The bump is a commit of exactly these two files, so neither may already carry
# someone else's edits: a deploy would otherwise push them under a release
# message that does not describe them.
& git -C $root diff --quiet -- Cargo.toml Cargo.lock
if ($LASTEXITCODE -ne 0) { throw 'Cargo.toml or Cargo.lock has uncommitted changes; commit them before deploying.' }
& git -C $root diff --cached --quiet -- Cargo.toml Cargo.lock
if ($LASTEXITCODE -ne 0) { throw 'Cargo.toml or Cargo.lock has staged changes; commit them before deploying.' }
$branch = (& git -C $root rev-parse --abbrev-ref HEAD).Trim()
if ($LASTEXITCODE -ne 0 -or $branch -ne 'main') { throw "deploy-workshop pushes main; the current branch is '$branch'." }

# -- 1: the bump --------------------------------------------------------------
# Cargo.toml's [package] version is the only `version =` line at column 0;
# dependencies' version keys are nested inside their tables.
$manifestText = [IO.File]::ReadAllText($manifest)
$m = [regex]::Match($manifestText, '(?m)^version\s*=\s*"(\d+)\.(\d+)\.(\d+)"\s*$')
if (-not $m.Success) { throw 'no package version = "major.minor.patch" line in Cargo.toml' }
$next = [int]$m.Groups[3].Value + 1
$version = "{0}.{1}.{2}" -f $m.Groups[1].Value, $m.Groups[2].Value, $next
# splice exactly the patch digits, so every other byte of the file is untouched
$patchStart = $m.Groups[3].Index
$manifestText = $manifestText.Substring(0, $patchStart) + [string]$next + $manifestText.Substring($patchStart + $m.Groups[3].Length)
[IO.File]::WriteAllText($manifest, $manifestText)

# Cargo.lock carries the same package a second time. `cargo build --locked`
# fails if the two disagree, and the lock entry is the one a deploy forgets.
$lockText = [IO.File]::ReadAllText($lock)
$m = [regex]::Match($lockText, 'name = "quire-gpui"\r?\nversion = "(\d+)\.(\d+)\.(\d+)"')
if (-not $m.Success) { throw 'no quire-gpui package entry in Cargo.lock' }
$patchStart = $m.Groups[3].Index
$lockText = $lockText.Substring(0, $patchStart) + [string]$next + $lockText.Substring($patchStart + $m.Groups[3].Length)
[IO.File]::WriteAllText($lock, $lockText)
Write-Output "Version: $version"

# -- 2: the build -------------------------------------------------------------
& cargo build --release --locked --manifest-path $manifest
if ($LASTEXITCODE -ne 0) { throw "cargo build failed with exit code $LASTEXITCODE" }
$exe = Join-Path $root 'target\release\quire-gpui.exe'
if (!(Test-Path -LiteralPath $exe -PathType Leaf)) { throw "Release executable not found: $exe" }

# -- 3: the executable's own identity -----------------------------------------
& (Join-Path $root 'tools\verify-windows-manifest.ps1') -Path $exe
if ($LASTEXITCODE -ne 0) { throw 'the release executable failed the manifest check' }

# -- 4: the bump, as its own commit -------------------------------------------
& git -C $root add -- Cargo.toml Cargo.lock
& git -C $root commit -m "chore(release): $version"
if ($LASTEXITCODE -ne 0) { throw 'could not commit the version bump' }
& git -C $root push origin main
if ($LASTEXITCODE -ne 0) { throw 'could not push the version bump' }

# -- 5: the copy, last --------------------------------------------------------
$workshop = 'C:\workshop'
$destination = Join-Path $workshop "quire-gpui-$version"
$target = Join-Path $destination "quire-gpui-$version.exe"
New-Item -ItemType Directory -Force -Path $destination | Out-Null
Copy-Item -LiteralPath $exe -Destination $target -Force
$sourceHash = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash
$targetHash = (Get-FileHash -LiteralPath $target -Algorithm SHA256).Hash
if ($sourceHash -ne $targetHash) { throw 'the workshop copy differs from the built executable' }
$info = (Get-Item -LiteralPath $target).VersionInfo
if ($info.ProductVersion -ne $version) { throw "the workshop executable says $($info.ProductVersion), expected $version" }
Write-Output "Deployed: $destination"
Write-Output "Executable: $target"
Write-Output "Version: $version"

# -- 6: keep the everyday launch entry on this release -------------------------
# The 2026-11-06 installer left a Start Menu shortcut pointing at the old
# unversioned %LOCALAPPDATA%\Programs\Quire GPUI\quire-gpui.exe. HKCU Run and the
# workshop moved on, so a manual launch could show an old UI while the hidden
# autostart process was already new. Repoint the Start Menu shortcut (and a
# desktop shortcut if one exists) at the versioned workshop executable, and
# rewrite the Run entry now instead of waiting for the first launch to do it.
$shell = New-Object -ComObject WScript.Shell
$shortcutPaths = @(
    (Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\Quire GPUI.lnk')
)
$desktopShortcut = Join-Path ([Environment]::GetFolderPath('Desktop')) 'Quire GPUI.lnk'
if (Test-Path -LiteralPath $desktopShortcut -PathType Leaf) {
    $shortcutPaths += $desktopShortcut
}
foreach ($shortcutPath in $shortcutPaths) {
    if (Test-Path -LiteralPath $shortcutPath -PathType Leaf) {
        $shortcut = $shell.CreateShortcut($shortcutPath)
        $shortcut.TargetPath = $target
        $shortcut.Arguments = ''
        $shortcut.WorkingDirectory = $destination
        $shortcut.IconLocation = "$target,0"
        $shortcut.Save()
        Write-Output "Shortcut: $shortcutPath"
    }
}
$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
Set-ItemProperty -Path $runKey -Name 'Quire GPUI' -Value ('"' + $target + '" --autostart')
Write-Output "Autostart: $target"

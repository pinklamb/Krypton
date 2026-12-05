# Install Krypton on Windows for PowerShell and cmd (macOS, Linux, WSL, Git Bash: use install.sh).
#
#   irm https://raw.githubusercontent.com/pinklamb/Krypton/main/install.ps1 | iex
#   powershell -ExecutionPolicy Bypass -File install.ps1      (from a clone: installs that clone)
#
# It needs git and Docker Desktop, and does four things: clones Krypton (or updates the clone), builds the krypton image, writes a
# `krypton` command (%USERPROFILE%\.krypton\bin\krypton.cmd, which runs ..\krypton.ps1), and adds that folder to your user PATH if it is
# not there yet. Run it again any time to update. Settings: KRYPTON_SRC (where the clone lives, default ~\Krypton), KRYPTON_IMAGE.
param([switch]$NoModifyPath)   # -NoModifyPath (or KRYPTON_NO_MODIFY_PATH=1): print the PATH step instead of doing it
$ErrorActionPreference = 'Stop'
$RepoUrl = 'https://github.com/pinklamb/Krypton.git'
$Image = if ($env:KRYPTON_IMAGE) { $env:KRYPTON_IMAGE } else { 'krypton' }

function Stop-Install([string]$Message, [int]$Code = 1) {
  [Console]::Error.WriteLine("krypton install: $Message")
  exit $Code
}

# ---- what it needs
if (-not (Get-Command git -ErrorAction SilentlyContinue)) { Stop-Install 'git is not installed. Install it (https://git-scm.com/download/win), then run this again.' 11 }
if (-not (Get-Command docker -ErrorAction SilentlyContinue)) {
  Stop-Install 'Docker is not installed. Install Docker Desktop (https://docs.docker.com/desktop/setup/install/windows-install/), then run this again.' 11
}
docker info *> $null
if ($LASTEXITCODE -ne 0) { Stop-Install 'Docker is not running. Start Docker Desktop, then run this again.' 11 }

# ---- the code: this clone, KRYPTON_SRC, or a fresh clone in ~\Krypton
$here = if ($PSScriptRoot) { $PSScriptRoot } else { '' }
if (-not $env:KRYPTON_SRC -and $here -and (Test-Path (Join-Path $here 'client\Cargo.toml'))) { $Src = $here }
elseif ($env:KRYPTON_SRC) { $Src = $env:KRYPTON_SRC }
else { $Src = Join-Path $HOME 'Krypton' }
if (Test-Path (Join-Path $Src '.git')) {
  "Updating Krypton in $Src"
  git -C $Src pull --ff-only
  if ($LASTEXITCODE -ne 0) { Stop-Install "could not update $Src (local changes, or no internet?). Fix that, then run this again." 12 }
} elseif (Test-Path $Src) {
  Stop-Install "$Src exists but is not a Krypton clone. Move it, or set KRYPTON_SRC to another folder." 12
} else {
  "Downloading Krypton into $Src"
  git clone --depth 1 $RepoUrl $Src
  if ($LASTEXITCODE -ne 0) { Stop-Install "could not clone $RepoUrl. Check your internet connection, then run this again." 12 }
}

# ---- the image
"Building the $Image image (the first build takes a few minutes)"
docker build -t $Image (Join-Path $Src 'client')
if ($LASTEXITCODE -ne 0) { Stop-Install 'could not build the image. Check that Docker Desktop is running and has a few GB of disk space, then run this again.' 12 }

# ---- the command: krypton.cmd on PATH (works in cmd and in PowerShell under any execution policy), krypton.ps1 beside it does the work
$Bin = Join-Path $HOME '.krypton\bin'
New-Item -ItemType Directory -Force $Bin | Out-Null
$launcher = @'
# The krypton command, written by Krypton's install.ps1. Run install.ps1 again (or krypton update) to update.
$image = if ($env:KRYPTON_IMAGE) { $env:KRYPTON_IMAGE } else { '__IMAGE__' }
$src = if ($env:KRYPTON_SRC) { $env:KRYPTON_SRC } else { '__SRC__' }
if (-not (Get-Command docker -ErrorAction SilentlyContinue)) {
  [Console]::Error.WriteLine('krypton: Docker is not installed. Install Docker Desktop (https://docs.docker.com/get-docker/), then run this again.'); exit 11
}
if ($args.Count -gt 0 -and $args[0] -eq 'update') {
  git -C $src pull --ff-only
  if ($LASTEXITCODE -ne 0) { [Console]::Error.WriteLine("krypton: could not update the code in $src. Check your internet connection, then run krypton update again."); exit 12 }
  docker build -t $image (Join-Path $src 'client')
  if ($LASTEXITCODE -ne 0) { [Console]::Error.WriteLine("krypton: could not build the image from $src\client. Check that Docker Desktop is running and has disk space, then run krypton update again."); exit 12 }
  'Krypton is up to date.'; exit 0
}
$tty = @(); if (-not [Console]::IsInputRedirected -and -not [Console]::IsOutputRedirected) { $tty = @('-it') }
$port = @(); if ($args.Count -eq 0 -or $args[0] -eq 'setup') { $port = @('-p', '127.0.0.1:7777:7777') }
docker run --rm --pull never @tty @port -v krypton-home:/krypton-home -v "$((Get-Location).ProviderPath):/repo" $image @args
$status = $LASTEXITCODE
if ($status -eq 125) {
  docker info *> $null
  if ($LASTEXITCODE -ne 0) { [Console]::Error.WriteLine('krypton: Docker is not running. Start Docker Desktop, then run this again.'); exit 11 }
  [Console]::Error.WriteLine('krypton: the image is not built yet. Run: krypton update'); exit 12
}
if ($status -eq 75) { & $PSCommandPath update; exit $LASTEXITCODE }
exit $status
'@
$launcher = $launcher.Replace('__IMAGE__', $Image.Replace("'", "''")).Replace('__SRC__', $Src.Replace("'", "''"))
# krypton.ps1 stays one folder up, off PATH: found on PATH it would win over krypton.cmd in PowerShell and could be blocked by the
# execution policy
Set-Content -Path (Join-Path $HOME '.krypton\krypton.ps1') -Value $launcher -Encoding UTF8
Set-Content -Path (Join-Path $Bin 'krypton.cmd') -Encoding ASCII -Value @'
@echo off
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0..\krypton.ps1" %*
exit /b %ERRORLEVEL%
'@

# ---- PATH (the user's own, no administrator rights needed)
$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
if ($NoModifyPath -or $env:KRYPTON_NO_MODIFY_PATH) {
  if (-not (($userPath -split ';') -contains $Bin)) { "Add $Bin to your PATH to use krypton." }
} elseif (-not (($userPath -split ';') -contains $Bin)) {
  [Environment]::SetEnvironmentVariable('Path', (@($userPath, $Bin) | Where-Object { $_ }) -join ';', 'User')
  $env:Path = "$env:Path;$Bin"
  "Added $Bin to your PATH. Open a new terminal before the first krypton (this one works already)."
}

''
"Krypton is installed: $Bin\krypton.cmd"
'Next, in your project:  cd your-project; krypton'

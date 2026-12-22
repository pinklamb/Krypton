# Install Krypton on Windows for PowerShell and cmd (macOS, Linux, WSL, Git Bash: use install.sh).
#
#   irm https://raw.githubusercontent.com/pinklamb/Krypton/main/install.ps1 | iex
#   powershell -ExecutionPolicy Bypass -File install.ps1 -NoModifyPath    (leave your PATH alone)
#
# It downloads krypton.exe from the latest GitHub release, checks it against the release's SHA256SUMS, puts it in
# %USERPROFILE%\.krypton\bin, and adds that folder to your user PATH if it is not there yet. Nothing else is needed: no Docker, no Rust.
# Run it again, or `krypton update`, to update. Settings: KRYPTON_VERSION (a release such as 2.3.0; default the latest),
# KRYPTON_DOWNLOAD_URL (a mirror holding the release files and SHA256SUMS).
param([switch]$NoModifyPath)   # -NoModifyPath (or KRYPTON_NO_MODIFY_PATH=1): print the PATH step instead of doing it
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'   # the progress bar makes Invoke-WebRequest many times slower in Windows PowerShell
$Repo = 'pinklamb/Krypton'
$Asset = 'krypton-windows-x64.exe'          # also runs on Windows on ARM, which runs x64 programs

function Stop-Install([string]$Message, [int]$Code = 1) {
  [Console]::Error.WriteLine("krypton install: $Message")
  exit $Code
}

if (-not [Environment]::Is64BitOperatingSystem) { Stop-Install 'Krypton needs 64-bit Windows.' 11 }
$Base = if ($env:KRYPTON_DOWNLOAD_URL) { $env:KRYPTON_DOWNLOAD_URL.TrimEnd('/') } elseif ($env:KRYPTON_VERSION) { "https://github.com/$Repo/releases/download/v$($env:KRYPTON_VERSION.TrimStart('v'))" } else { "https://github.com/$Repo/releases/latest/download" }
$Bin = Join-Path $HOME '.krypton\bin'
New-Item -ItemType Directory -Force $Bin | Out-Null
$Tmp = Join-Path ([IO.Path]::GetTempPath()) ("krypton-install-" + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force $Tmp | Out-Null

try {
  # ---- download and check
  "Downloading $Asset"
  try {
    Invoke-WebRequest -UseBasicParsing -Uri "$Base/$Asset" -OutFile (Join-Path $Tmp 'krypton.exe')
    Invoke-WebRequest -UseBasicParsing -Uri "$Base/SHA256SUMS" -OutFile (Join-Path $Tmp 'SHA256SUMS')
  } catch {
    Stop-Install "could not download from $Base ($($_.Exception.Message)). Check your internet connection (or that the release exists), then run this again." 12
  }
  $expected = $null
  foreach ($line in Get-Content (Join-Path $Tmp 'SHA256SUMS')) {
    $words = $line -split '\s+'
    if ($words.Count -ge 2 -and $words[1].TrimStart('*') -eq $Asset) { $expected = $words[0].ToLowerInvariant() }
  }
  if (-not $expected) { Stop-Install "SHA256SUMS does not list $Asset. Nothing was installed." 12 }
  $actual = (Get-FileHash -Algorithm SHA256 (Join-Path $Tmp 'krypton.exe')).Hash.ToLowerInvariant()
  if ($actual -ne $expected) { Stop-Install 'the download does not match its checksum. Nothing was installed; run this again.' 12 }
  & (Join-Path $Tmp 'krypton.exe') --version *> $null
  if ($LASTEXITCODE -ne 0) { Stop-Install 'the program does not start on this computer.' 12 }

  # ---- put it in place (a running krypton.exe cannot be overwritten, but it can be renamed)
  $exe = Join-Path $Bin 'krypton.exe'
  $old = Join-Path $Bin 'krypton.old.exe'
  if (Test-Path $old) { Remove-Item -Force $old -ErrorAction SilentlyContinue }
  if (Test-Path $exe) { Move-Item -Force $exe $old }
  Move-Item -Force (Join-Path $Tmp 'krypton.exe') $exe
} finally {
  Remove-Item -Recurse -Force $Tmp -ErrorAction SilentlyContinue
}

# ---- the Docker helpers an older install wrote
$oldCmd = Join-Path $Bin 'krypton.cmd'
$oldPs1 = Join-Path $HOME '.krypton\krypton.ps1'
if ((Test-Path $oldCmd) -and (Select-String -Quiet -Path $oldCmd -Pattern 'krypton.ps1')) { Remove-Item -Force $oldCmd }
if ((Test-Path $oldPs1) -and (Select-String -Quiet -Path $oldPs1 -Pattern 'docker run')) { Remove-Item -Force $oldPs1 }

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
"$(& $exe --version) is installed: $exe"
if ((Get-Command docker -ErrorAction SilentlyContinue)) {
  docker image inspect krypton *> $null
  if ($LASTEXITCODE -eq 0) { 'Krypton no longer uses Docker; you can remove the old image with: docker rmi krypton' }
}
'Next, in your project:  cd your-project; krypton'

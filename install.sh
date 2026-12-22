#!/bin/sh
# Install Krypton on macOS, Linux, WSL or Git Bash on Windows (Windows PowerShell or cmd: use install.ps1).
#
#   curl -fsSL https://raw.githubusercontent.com/pinklamb/Krypton/main/install.sh | sh
#   sh install.sh --no-modify-path    (do not touch your shell's startup file)
#   sh install.sh --from-source       (build it with Rust's cargo instead of downloading; from a clone, builds that clone)
#
# It downloads the krypton program for this computer from the latest GitHub release, checks it against the release's SHA256SUMS, puts it in
# your bin folder, and, only if that folder is not on your PATH yet, adds one line to your shell's startup file. Nothing else is needed:
# no Docker, no Rust. Run it again, or `krypton update`, to update. Settings: KRYPTON_VERSION (a release such as 2.3.0; default the latest),
# KRYPTON_BIN_DIR (where the program goes), KRYPTON_DOWNLOAD_URL (a mirror holding the release files and SHA256SUMS).
set -eu

REPO="pinklamb/Krypton"
MODIFY_PATH=yes
FROM_SOURCE=no
for arg in "$@"; do
  case "$arg" in
    --no-modify-path) MODIFY_PATH=no ;;
    --from-source) FROM_SOURCE=yes ;;
    -h|--help) sed -n '2,12p' "$0" 2>/dev/null | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "install.sh: unknown option $arg (try --help)" >&2; exit 2 ;;
  esac
done

say() { printf '%s\n' "$*"; }
fail() { printf 'krypton install: %s\n' "$*" >&2; exit "${2:-1}"; }

# ---- which computer
case "$(uname -s)" in
  Darwin) SYSTEM=macos ;;
  Linux) if grep -qi microsoft /proc/version 2>/dev/null; then SYSTEM=wsl; else SYSTEM=linux; fi ;;
  MINGW*|MSYS*|CYGWIN*) SYSTEM=gitbash ;;
  *) fail "this system ($(uname -s)) is not supported; Krypton runs on macOS, Linux, WSL and Windows" ;;
esac
case "$(uname -m)" in
  x86_64|amd64) ARCH=x64 ;;
  arm64|aarch64) ARCH=arm64 ;;
  *) ARCH="$(uname -m)" ;;
esac
case "$SYSTEM-$ARCH" in
  macos-x64|macos-arm64) ASSET="krypton-macos-$ARCH" ;;
  linux-x64|linux-arm64|wsl-x64|wsl-arm64) ASSET="krypton-linux-$ARCH" ;;
  gitbash-x64) ASSET="krypton-windows-x64.exe" ;;
  *) ASSET="" ;;
esac
EXE=krypton
[ "$SYSTEM" = gitbash ] && EXE=krypton.exe

# ---- where it goes
if [ -n "${KRYPTON_BIN_DIR:-}" ]; then
  BIN="$KRYPTON_BIN_DIR"
elif [ "$SYSTEM" = gitbash ]; then
  BIN="$HOME/bin"            # Git Bash puts ~/bin on PATH by itself
else
  BIN="$HOME/.local/bin"
fi
mkdir -p "$BIN"
TMP="$(mktemp -d 2>/dev/null || mktemp -d -t krypton)"
trap 'rm -rf "$TMP"' EXIT INT TERM

fetch() { # url file
  if command -v curl >/dev/null 2>&1; then curl -fsSL --retry 2 -o "$2" "$1"
  elif command -v wget >/dev/null 2>&1; then wget -q -O "$2" "$1"
  else fail "neither curl nor wget is installed; install one, then run this again." 11
  fi
}

sha256() {
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | cut -d' ' -f1
  elif command -v shasum >/dev/null 2>&1; then shasum -a 256 "$1" | cut -d' ' -f1
  else fail "cannot check the download: neither sha256sum nor shasum is installed." 11
  fi
}

if [ "$FROM_SOURCE" = yes ]; then
  # ---- build with cargo: this clone, or the latest code from GitHub
  command -v cargo >/dev/null 2>&1 || fail "--from-source needs Rust's cargo (https://rustup.rs). Or leave out --from-source to download the program." 11
  here=$(cd "$(dirname "$0")" 2>/dev/null && pwd || true)
  if [ -n "$here" ] && [ -f "$here/client/Cargo.toml" ]; then
    SRC="$here/client"
  else
    command -v git >/dev/null 2>&1 || fail "--from-source needs git to download the code." 11
    git clone --depth 1 "https://github.com/$REPO.git" "$TMP/src" || fail "could not download the code. Check your internet connection, then run this again." 12
    SRC="$TMP/src/client"
  fi
  say "Building Krypton from $SRC (a few minutes the first time)"
  cargo build --release --locked --manifest-path "$SRC/Cargo.toml" --target-dir "$TMP/target" || fail "the build failed; see the messages above." 12
  cp "$TMP/target/release/$EXE" "$TMP/$EXE"
else
  # ---- download the release
  [ -n "$ASSET" ] || fail "no ready-made Krypton is built for $SYSTEM on $(uname -m). Install Rust (https://rustup.rs) and run: sh install.sh --from-source" 11
  if [ -n "${KRYPTON_DOWNLOAD_URL:-}" ]; then
    BASE="${KRYPTON_DOWNLOAD_URL%/}"
  elif [ -n "${KRYPTON_VERSION:-}" ]; then
    BASE="https://github.com/$REPO/releases/download/v${KRYPTON_VERSION#v}"
  else
    BASE="https://github.com/$REPO/releases/latest/download"
  fi
  say "Downloading $ASSET"
  fetch "$BASE/$ASSET" "$TMP/$EXE" || fail "could not download $BASE/$ASSET. Check your internet connection (or that the release exists), then run this again." 12
  fetch "$BASE/SHA256SUMS" "$TMP/SHA256SUMS" || fail "could not download SHA256SUMS from $BASE, so the program cannot be checked. Nothing was installed." 12
  expected="$(awk -v name="$ASSET" '{ file=$2; sub(/^\*/, "", file); if (file == name) print $1 }' "$TMP/SHA256SUMS")"
  [ -n "$expected" ] || fail "SHA256SUMS does not list $ASSET. Nothing was installed." 12
  [ "$(sha256 "$TMP/$EXE")" = "$expected" ] || fail "the download does not match its checksum. Nothing was installed; run this again." 12
fi
chmod +x "$TMP/$EXE"
"$TMP/$EXE" --version >/dev/null 2>&1 || fail "the program does not start on this computer. Try: sh install.sh --from-source" 12
# Windows will not overwrite a running program, but lets it be renamed
[ "$SYSTEM" = gitbash ] && [ -f "$BIN/$EXE" ] && mv -f "$BIN/$EXE" "$BIN/krypton.old.exe" 2>/dev/null || true
mv -f "$TMP/$EXE" "$BIN/$EXE"
# an older install's Docker helper of the same name is replaced above; on Git Bash it was the extensionless file
[ "$SYSTEM" = gitbash ] && [ -f "$BIN/krypton" ] && grep -q "docker run" "$BIN/krypton" 2>/dev/null && rm -f "$BIN/krypton"

# ---- PATH
case ":$PATH:" in
  *":$BIN:"*) on_path=yes ;;
  *) on_path=no ;;
esac
if [ "$on_path" = no ]; then
  case "${SHELL:-}" in
    *zsh) rc="$HOME/.zshrc" ;;
    *fish) rc="" ;;
    *) if [ "$SYSTEM" = macos ] && [ ! -f "$HOME/.bashrc" ]; then rc="$HOME/.bash_profile"; else rc="$HOME/.bashrc"; fi ;;
  esac
  line="export PATH=\"$BIN:\$PATH\"  # added by Krypton's install.sh"
  if [ "$MODIFY_PATH" = yes ] && [ -n "$rc" ]; then
    grep -qsF "added by Krypton's install.sh" "$rc" || printf '\n%s\n' "$line" >> "$rc"
    say "Added $BIN to your PATH in $rc. Open a new terminal (or run: . $rc) before the first krypton."
  else
    say "Add $BIN to your PATH to use krypton, for example:  $line"
    case "${SHELL:-}" in *fish) say "(fish: fish_add_path $BIN)" ;; esac
  fi
fi

say ""
say "$("$BIN/$EXE" --version) is installed: $BIN/$EXE"
command -v docker >/dev/null 2>&1 && docker image inspect krypton >/dev/null 2>&1 && say "Krypton no longer uses Docker; you can remove the old image with: docker rmi krypton"
say "Next, in your project:  cd your-project && krypton"

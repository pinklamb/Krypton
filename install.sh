#!/bin/sh
# Install Krypton on macOS, Linux, WSL or Git Bash on Windows (Windows PowerShell or cmd: use install.ps1).
#
#   curl -fsSL https://raw.githubusercontent.com/pinklamb/Krypton/main/install.sh | sh
#   sh install.sh                     (from a clone: installs that clone)
#   sh install.sh --no-modify-path    (do not touch your shell's startup file)
#
# It needs git and Docker, and does four things: clones Krypton (or updates the clone), builds the krypton image, writes a small
# `krypton` command into your bin folder, and, only if that folder is not on your PATH yet, adds one line to your shell's startup file.
# Run it again any time to update. Settings: KRYPTON_SRC (where the clone lives, default ~/Krypton), KRYPTON_IMAGE (default krypton),
# KRYPTON_BIN_DIR (where the command goes).
set -eu

REPO_URL="https://github.com/pinklamb/Krypton.git"
IMAGE="${KRYPTON_IMAGE:-krypton}"
MODIFY_PATH=yes
for arg in "$@"; do
  case "$arg" in
    --no-modify-path) MODIFY_PATH=no ;;
    -h|--help) sed -n '2,12p' "$0" 2>/dev/null | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "install.sh: unknown option $arg (try --help)" >&2; exit 2 ;;
  esac
done

say() { printf '%s\n' "$*"; }
fail() { printf 'krypton install: %s\n' "$*" >&2; exit "${2:-1}"; }

# ---- which system
case "$(uname -s)" in
  Darwin) SYSTEM=macos ;;
  Linux) if grep -qi microsoft /proc/version 2>/dev/null; then SYSTEM=wsl; else SYSTEM=linux; fi ;;
  MINGW*|MSYS*|CYGWIN*) SYSTEM=gitbash ;;
  *) fail "this system ($(uname -s)) is not supported; Krypton runs on macOS, Linux, WSL and Windows" ;;
esac

docker_help() {
  case "$SYSTEM" in
    macos) say "Install Docker Desktop: https://docs.docker.com/desktop/setup/install/mac-install/" ;;
    linux) say "Install Docker Engine: https://docs.docker.com/engine/install/ (then: sudo usermod -aG docker \$USER, and log out and in)" ;;
    wsl) say "Install Docker Desktop on Windows and turn on WSL integration for this distribution (Settings > Resources > WSL integration)" ;;
    gitbash) say "Install Docker Desktop: https://docs.docker.com/desktop/setup/install/windows-install/" ;;
  esac
}

# ---- what it needs
command -v git >/dev/null 2>&1 || fail "git is not installed. Install it (https://git-scm.com/downloads), then run this again." 11
if ! command -v docker >/dev/null 2>&1; then
  docker_help >&2
  fail "Docker is not installed; run this again once it is." 11
fi
if ! out=$(docker info 2>&1); then
  case "$out" in
    *"permission denied"*) fail "Docker is installed but you may not use it yet. Run: sudo usermod -aG docker \$USER, log out and back in, then run this again." 11 ;;
    *) fail "Docker is not running. Start Docker Desktop (or: sudo systemctl start docker), then run this again." 11 ;;
  esac
fi

# ---- the code: this clone, KRYPTON_SRC, or a fresh clone in ~/Krypton
here=$(cd "$(dirname "$0")" 2>/dev/null && pwd || true)
if [ -z "${KRYPTON_SRC:-}" ] && [ -n "$here" ] && [ -f "$here/client/Cargo.toml" ]; then
  SRC="$here"
else
  SRC="${KRYPTON_SRC:-$HOME/Krypton}"
fi
if [ -d "$SRC/.git" ]; then
  say "Updating Krypton in $SRC"
  git -C "$SRC" pull --ff-only || fail "could not update $SRC (local changes, or no internet?). Fix that, then run this again." 12
elif [ -e "$SRC" ]; then
  fail "$SRC exists but is not a Krypton clone. Move it, or set KRYPTON_SRC to another folder." 12
else
  say "Downloading Krypton into $SRC"
  git clone --depth 1 "$REPO_URL" "$SRC" || fail "could not clone $REPO_URL. Check your internet connection, then run this again." 12
fi

# ---- the image
say "Building the $IMAGE image (the first build takes a few minutes)"
docker build -t "$IMAGE" "$SRC/client" || fail "could not build the image. Check that Docker is running and has a few GB of disk space, then run this again." 12

# ---- the command
if [ -n "${KRYPTON_BIN_DIR:-}" ]; then
  BIN="$KRYPTON_BIN_DIR"
elif [ "$SYSTEM" = gitbash ]; then
  BIN="$HOME/bin"            # Git Bash puts ~/bin on PATH by itself
else
  BIN="$HOME/.local/bin"
fi
mkdir -p "$BIN"
cat > "$BIN/krypton" <<EOF
#!/bin/sh
# The krypton command, written by Krypton's install.sh. Run install.sh again (or krypton update) to update.
image="\${KRYPTON_IMAGE:-$IMAGE}" src="\${KRYPTON_SRC:-$SRC}" here="\$PWD"
command -v docker >/dev/null 2>&1 || { echo "krypton: Docker is not installed. Install it (https://docs.docker.com/get-docker/), then run this again." >&2; exit 11; }
if [ "\${1:-}" = update ]; then
  git -C "\$src" pull --ff-only || { echo "krypton: could not update the code in \$src. Check your internet connection, then run krypton update again." >&2; exit 12; }
  docker build -t "\$image" "\$src/client" || { echo "krypton: could not build the image from \$src/client. Check that Docker is running and has disk space, then run krypton update again." >&2; exit 12; }
  echo "Krypton is up to date."; exit 0
fi
command -v cygpath >/dev/null 2>&1 && here="\$(cygpath -w "\$PWD")"
tty=""; [ -t 0 ] && [ -t 1 ] && tty="-it"
port=""; { [ \$# -eq 0 ] || [ "\$1" = setup ]; } && port="-p 127.0.0.1:7777:7777"
MSYS_NO_PATHCONV=1 docker run --rm --pull never \$tty \$port -v krypton-home:/krypton-home -v "\$here:/repo" "\$image" "\$@"
status=\$?
if [ "\$status" -eq 125 ]; then
  docker info >/dev/null 2>&1 || { echo "krypton: Docker is not running. Start it, then run this again." >&2; exit 11; }
  echo "krypton: the \$image image is not built yet. Run: krypton update" >&2; exit 12
fi
[ "\$status" -eq 75 ] && exec "\$0" update
exit "\$status"
EOF
chmod +x "$BIN/krypton"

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
    [ "${SHELL:-}" != "${SHELL%fish}" ] && say "(fish: fish_add_path $BIN)"
  fi
fi

say ""
say "Krypton is installed ($SYSTEM): $BIN/krypton"
say "Next, in your project:  cd your-project && krypton"

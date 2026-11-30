#!/bin/sh
# Builds the Rust Barik Enhanced from this checkout and installs it to /Applications.
# Run on macOS 14+:   barik-rs/scripts/install.sh
# Your current "Barik Enhanced.app" is kept as "Barik Enhanced (previous).app" for rollback.
set -eu
cd "$(dirname "$0")/.."

APP_NAME="Barik Enhanced"
DEST="/Applications/$APP_NAME.app"
BACKUP="/Applications/$APP_NAME (previous).app"

say() { printf '\033[1m==> %s\033[0m\n' "$1"; }
die() { printf 'error: %s\n' "$1" >&2; exit 1; }

[ "$(uname -s)" = Darwin ] || die "run this on macOS"
major=$(sw_vers -productVersion | cut -d. -f1)
[ "$major" -ge 14 ] || die "macOS 14 or newer is required (found $(sw_vers -productVersion))"
[ -d assets/Assets.xcassets ] && [ -f bundle/Info.plist ] || die "barik-rs is incomplete: assets/Assets.xcassets or bundle/Info.plist is missing"

if ! xcode-select -p >/dev/null 2>&1; then
    say "Installing the Xcode Command Line Tools (needed to link the app)"
    xcode-select --install || true
    die "finish the Command Line Tools install in the dialog, then run this script again"
fi

if ! command -v cargo >/dev/null 2>&1; then
    [ -x "$HOME/.cargo/bin/cargo" ] && PATH="$HOME/.cargo/bin:$PATH"
fi
if ! command -v cargo >/dev/null 2>&1; then
    printf 'Rust is not installed. Install it now with rustup (https://rustup.rs)? [y/N] '
    read -r answer
    case "$answer" in
        y|Y) curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
             PATH="$HOME/.cargo/bin:$PATH" ;;
        *) die "Rust is required; install it from https://rustup.rs and run this again" ;;
    esac
fi

say "Building (first build downloads crates and takes a few minutes)"
scripts/bundle.sh
BUILT="target/$APP_NAME.app"
[ -d "$BUILT" ] || die "build did not produce $BUILT"

if pgrep -x BarikEnhanced >/dev/null 2>&1 || pgrep -f "$APP_NAME.app/Contents/MacOS" >/dev/null 2>&1; then
    say "Quitting the running $APP_NAME"
    osascript -e "tell application \"$APP_NAME\" to quit" >/dev/null 2>&1 || true
    sleep 2
    pkill -f "$APP_NAME.app/Contents/MacOS" 2>/dev/null || true
fi

if [ -d "$DEST" ]; then
    say "Keeping your current app as \"$APP_NAME (previous).app\""
    rm -rf "$BACKUP"
    mv "$DEST" "$BACKUP"
fi

say "Installing to $DEST"
ditto "$BUILT" "$DEST"

say "Launching"
open "$DEST"

cat <<EOF

Installed $(defaults read "$DEST/Contents/Info.plist" CFBundleShortVersionString) (Rust).
Errors are logged to Console.app: search for "barik:".

Roll back to the previous app:
  osascript -e 'tell application "$APP_NAME" to quit'; rm -rf "$DEST" && mv "$BACKUP" "$DEST" && open "$DEST"
EOF
if command -v brew >/dev/null 2>&1 && brew list --cask barik-enhanced >/dev/null 2>&1; then
    echo
    echo "Note: Homebrew's barik-enhanced cask is installed; 'brew upgrade' would replace this build with the Swift release."
fi

#!/bin/sh
# Builds "Tada.app" in dist/, ad-hoc signs it, and optionally installs it.
set -eu

here=$(cd "$(dirname "$0")/.." && pwd)
cd "$here"

install=0
for arg in "$@"; do
    case "$arg" in
        --install) install=1 ;;
        -h | --help)
            printf 'usage: %s [--install]\n' "$0"
            exit 0
            ;;
        *)
            printf 'unknown option: %s\n' "$arg" >&2
            exit 2
            ;;
    esac
done

# The toolchain lives off the main drive.
if [ -z "${CARGO_HOME:-}" ]; then
    export CARGO_HOME=/Volumes/Codex/rust/cargo
fi
if [ -z "${RUSTUP_HOME:-}" ]; then
    export RUSTUP_HOME=/Volumes/Codex/rust/rustup
fi

cargo_bin=$(command -v cargo 2>/dev/null || true)
if [ -z "$cargo_bin" ] && [ -x "$CARGO_HOME/bin/cargo" ]; then
    cargo_bin=$CARGO_HOME/bin/cargo
fi
if [ -z "$cargo_bin" ]; then
    printf 'cargo was not found on PATH or in %s/bin\n' "$CARGO_HOME" >&2
    exit 1
fi

export MACOSX_DEPLOYMENT_TARGET=14.0

"$cargo_bin" build --release --offline

app="dist/Tada.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "target/release/tada" "$app/Contents/MacOS/tada"
# The icon is committed; this build only copies it.
cp "assets/Tada.icns" "$app/Contents/Resources/Tada.icns"

cat > "$app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleExecutable</key>
	<string>tada</string>
	<key>CFBundleIconFile</key>
	<string>Tada</string>
	<key>CFBundleIdentifier</key>
	<string>dev.local.tada</string>
	<key>CFBundleName</key>
	<string>Tada</string>
	<key>CFBundleDisplayName</key>
	<string>Tada</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleShortVersionString</key>
	<string>0.1.0</string>
	<key>CFBundleVersion</key>
	<string>0.1.0</string>
	<key>LSMinimumSystemVersion</key>
	<string>14.0</string>
	<key>LSUIElement</key>
	<true/>
	<key>NSHighResolutionCapable</key>
	<true/>
</dict>
</plist>
PLIST

codesign --force --sign - "$app"
codesign --verify --strict "$app"
printf 'Built %s\n' "$app"

if [ "$install" -eq 0 ]; then
    exit 0
fi

dest="/Volumes/Codex/Applications"
mkdir -p "$dest"

# Quit a running copy first, or the copy would land in a live bundle.
quit_app() {
    if pgrep -x "$1" >/dev/null 2>&1; then
        printf 'Quitting the running %s\n' "$1"
        osascript -e "tell application id \"$2\" to quit" >/dev/null 2>&1 || true
        tries=0
        while pgrep -x "$1" >/dev/null 2>&1 && [ "$tries" -lt 30 ]; do
            sleep 0.1
            tries=$((tries + 1))
        done
        if pgrep -x "$1" >/dev/null 2>&1; then
            pkill -x "$1" >/dev/null 2>&1 || true
            sleep 0.2
        fi
    fi
}

quit_app tada dev.local.tada
quit_app ai-quota dev.local.aiquota

# Remove the old bundle only when it is the old app, never a different one.
old_app="$dest/AI Quota.app"
if [ -f "$old_app/Contents/Info.plist" ]; then
    old_id=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$old_app/Contents/Info.plist" 2>/dev/null || true)
    if [ "$old_id" = "dev.local.aiquota" ]; then
        rm -rf "$old_app"
    fi
fi

rm -rf "$dest/Tada.app"
cp -R "$app" "$dest/Tada.app"
codesign --verify --strict "$dest/Tada.app"
printf 'Installed %s\n' "$dest/Tada.app"

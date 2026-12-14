#!/bin/sh
# Builds "Tada.app" in dist/, signs it, and optionally installs it.
# The signature is ad-hoc unless TADA_SIGN_IDENTITY names a Developer ID.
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

# Settings for this machine only, such as TADA_INSTALL_DIR or CARGO_HOME.
# Git ignores the file.
if [ -f local.env ]; then
    set -a
    # shellcheck disable=SC1091
    . ./local.env
    set +a
fi

cargo_home=${CARGO_HOME:-$HOME/.cargo}
cargo_bin=$(command -v cargo 2>/dev/null || true)
if [ -z "$cargo_bin" ] && [ -x "$cargo_home/bin/cargo" ]; then
    cargo_bin=$cargo_home/bin/cargo
fi
if [ -z "$cargo_bin" ]; then
    printf 'cargo was not found on PATH or in %s/bin. Install Rust from https://rustup.rs\n' \
        "$cargo_home" >&2
    exit 1
fi

export MACOSX_DEPLOYMENT_TARGET=14.0

"$cargo_bin" build --release --locked

app="dist/Tada.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "target/release/tada" "$app/Contents/MacOS/tada"
# The icon is committed; this build only copies it.
cp "assets/Tada.icns" "$app/Contents/Resources/Tada.icns"

# The version comes from Cargo.toml.
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)
sed "s/VERSION/$version/" Info.plist > "$app/Contents/Info.plist"

if [ -n "${TADA_SIGN_IDENTITY:-}" ]; then
    codesign --force --options runtime --timestamp --sign "$TADA_SIGN_IDENTITY" "$app"
else
    codesign --force --sign - "$app"
fi
codesign --verify --strict "$app"
printf 'Built %s\n' "$app"

if [ "$install" -eq 0 ]; then
    exit 0
fi

dest=${TADA_INSTALL_DIR:-/Applications}
mkdir -p "$dest"
me=$(id -u)

# The process ids whose executable is exactly this path and that belong to me.
# comm is the full executable path, spaces included; awk compares it literally.
running_copies() {
    /bin/ps -axo uid=,pid=,comm= | /usr/bin/awk -v me="$me" -v path="$1" '
        {
            uid = $1
            pid = $2
            exe = $0
            sub(/^[ \t]*[0-9]+[ \t]+[0-9]+[ \t]/, "", exe)
            if (uid == me && exe == path) print pid
        }'
}

bundle_id() {
    /usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$1/Contents/Info.plist" 2>/dev/null || true
}

# Stop the copies running from this exact path, so the copy never lands in a
# live bundle. SIGTERM is handled cleanly by the app.
quit_copies() {
    pids=$(running_copies "$1")
    if [ -z "$pids" ]; then
        return 0
    fi
    printf 'Quitting the running %s\n' "$1"
    # shellcheck disable=SC2086
    kill $pids 2>/dev/null || true
    tries=0
    while [ "$tries" -lt 30 ]; do
        sleep 0.1
        if [ -z "$(running_copies "$1")" ]; then
            return 0
        fi
        tries=$((tries + 1))
    done
    printf '%s is still running after 3 seconds; stop it and try again\n' "$1" >&2
    exit 1
}

# Refuse to replace a different app that happens to be called Tada.app.
if [ -e "$dest/Tada.app" ]; then
    id=$(bundle_id "$dest/Tada.app")
    # dev.local.tada is what builds before 0.1.0 used.
    if [ "$id" != "com.dexterbrylle.tada" ] && [ "$id" != "dev.local.tada" ]; then
        printf '%s is not Tada (bundle identifier %s); leaving it alone\n' \
            "$dest/Tada.app" "${id:-unreadable}" >&2
        exit 1
    fi
fi

quit_copies "$dest/Tada.app/Contents/MacOS/tada"
quit_copies "$dest/AI Quota.app/Contents/MacOS/ai-quota"

# Remove the old bundle only when it is the old app, never a different one.
old_app="$dest/AI Quota.app"
if [ -e "$old_app" ]; then
    old_id=$(bundle_id "$old_app")
    if [ "$old_id" = "dev.local.aiquota" ]; then
        rm -rf "$old_app"
    fi
fi

# Copy under a temporary name and check the copy first, so a failed copy never
# leaves the user without an app.
tmp="$dest/.Tada.app.installing.$$"
trap 'rm -rf "$tmp"' EXIT
rm -rf "$tmp"
cp -R "$app" "$tmp"
codesign --verify --strict "$tmp"
rm -rf "$dest/Tada.app"
mv "$tmp" "$dest/Tada.app"
printf 'Installed %s\n' "$dest/Tada.app"

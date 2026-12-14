#!/bin/sh
# Builds a Developer ID signed "Tada.app", packages it as
# dist/Tada-<version>-arm64.dmg, then notarizes, staples and checks the .dmg.
#
# Notarizing needs one of:
#   TADA_NOTARY_PROFILE   a notarytool keychain profile
#   APPLE_API_KEY_PATH, APPLE_API_KEY_ID, APPLE_API_ISSUER_ID   (used in CI)
set -eu

here=$(cd "$(dirname "$0")/.." && pwd)
cd "$here"

notarize=1
for arg in "$@"; do
    case "$arg" in
        --no-notarize) notarize=0 ;;
        -h | --help)
            printf 'usage: %s [--no-notarize]\n' "$0"
            exit 0
            ;;
        *)
            printf 'unknown option: %s\n' "$arg" >&2
            exit 2
            ;;
    esac
done

if [ -f local.env ]; then
    set -a
    # shellcheck disable=SC1091
    . ./local.env
    set +a
fi

fail() {
    printf '%s\n' "$1" >&2
    exit 1
}

[ "$(uname -m)" = "arm64" ] || fail 'Releases are built on Apple silicon only'

export TADA_SIGN_IDENTITY="${TADA_SIGN_IDENTITY:-Developer ID Application: Dexter Brylle Matos (X46B78P8XY)}"

# Fail before the build, not after it.
if [ "$notarize" -eq 1 ]; then
    if [ -n "${TADA_NOTARY_PROFILE:-}" ]; then
        set -- --keychain-profile "$TADA_NOTARY_PROFILE"
    elif [ -n "${APPLE_API_KEY_PATH:-}" ] && [ -n "${APPLE_API_KEY_ID:-}" ] &&
        [ -n "${APPLE_API_ISSUER_ID:-}" ]; then
        set -- --key "$APPLE_API_KEY_PATH" --key-id "$APPLE_API_KEY_ID" \
            --issuer "$APPLE_API_ISSUER_ID"
    else
        fail 'No notary credentials: set TADA_NOTARY_PROFILE, or APPLE_API_KEY_PATH, APPLE_API_KEY_ID and APPLE_API_ISSUER_ID'
    fi
fi

sh scripts/build-app.sh

version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)
name="Tada-$version-arm64.dmg"
dmg="dist/$name"
stage="dist/dmg-stage"

rm -rf "$stage" "$dmg" "$dmg.sha256"
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage"
cp -R dist/Tada.app "$stage/Tada.app"
ln -s /Applications "$stage/Applications"
hdiutil create -volname "Tada" -srcfolder "$stage" -ov -format UDZO "$dmg"
codesign --force --timestamp --sign "$TADA_SIGN_IDENTITY" "$dmg"
codesign --verify --strict "$dmg"

if [ "$notarize" -eq 1 ]; then
    # notarytool can exit 0 for a rejected submission, so read the status.
    result=$(xcrun notarytool submit "$dmg" "$@" --wait --output-format json)
    printf '%s\n' "$result"
    status=$(printf '%s' "$result" | plutil -extract status raw -o - -)
    if [ "$status" != "Accepted" ]; then
        id=$(printf '%s' "$result" | plutil -extract id raw -o - -)
        xcrun notarytool log "$id" "$@" >&2
        fail "Notarization ended with status $status"
    fi
    xcrun stapler staple "$dmg"
    xcrun stapler validate "$dmg"
    spctl --assess --type open --context context:primary-signature -v "$dmg"
    spctl --assess --type execute -v dist/Tada.app
fi

(cd dist && shasum -a 256 "$name" > "$name.sha256")
if [ "$notarize" -eq 1 ]; then
    printf 'Released %s\n' "$dmg"
else
    printf 'Built %s (not notarized: do not publish it)\n' "$dmg"
fi

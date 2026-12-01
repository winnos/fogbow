#!/usr/bin/env bash
set -euo pipefail

usage() {
    echo 'Usage: scripts/bundle-app.sh [--binary <path>] [--out <dir>]' >&2
    exit 2
}

binary=
out=
while [[ $# -gt 0 ]]; do
    case "$1" in
        --binary)
            [[ $# -ge 2 && -n $2 ]] || usage
            binary=$2
            ;;
        --out)
            [[ $# -ge 2 && -n $2 ]] || usage
            out=$2
            ;;
        *)
            usage
            ;;
    esac
    shift 2
done

if [[ -n $binary ]]; then
    [[ $binary == /* ]] || binary="$PWD/$binary"
fi
if [[ -n $out ]]; then
    if [[ ! -d $out ]]; then
        printf 'Bundle output is not a directory: %s\n' "$out" >&2
        exit 1
    fi
    out=$(cd -- "$out" && pwd -P)
fi
cd "$(dirname "$0")/.."

metadata=$(cargo metadata --no-deps --format-version 1 --offline)
version=$(printf '%s\n' "$metadata" | python3 -c '
import json, sys
packages = json.load(sys.stdin)["packages"]
version = next(package["version"] for package in packages if package["name"] == "tempest")
print(version.split("-", 1)[0].split("+", 1)[0])
')
if [[ -z $out ]]; then
    target=$(printf '%s\n' "$metadata" | python3 -c '
import json, sys
print(json.load(sys.stdin)["target_directory"])
')
    if [[ ! -n $target || ( -n $binary && ! -d $target ) ]]; then
        printf 'Invalid Cargo target directory: %s\n' "$target" >&2
        exit 1
    fi
    mkdir -p -- "$target/release/bundle"
    out=$(cd -- "$target/release/bundle" && pwd -P)
fi

destination="${out:?}/Tempest.app"
previous="${out:?}/.Tempest.app.previous"
if [[ -e $previous || -L $previous ]]; then
    if [[ -e $destination || -L $destination ]]; then
        rm -rf -- "${out:?}/.Tempest.app.previous"
    else
        mv -- "$previous" "$destination"
    fi
fi

if [[ -z $binary ]]; then
    binary=$(cargo build --release -p tempest --message-format=json-render-diagnostics | python3 -c '
import json, sys
executables = []
for line in sys.stdin:
    message = json.loads(line)
    if message.get("reason") == "compiler-artifact":
        target = message["target"]
        if target["name"] == "tempest" and "bin" in target["kind"] and message["executable"]:
            executables.append(message["executable"])
if len(executables) != 1:
    sys.exit("Expected one Tempest executable in the Cargo build output")
print(executables[0])
')
fi

if [[ ! -f $binary || ! -x $binary ]]; then
    printf 'Tempest binary is not executable: %s\n' "$binary" >&2
    exit 1
fi
min_macos=$(/usr/bin/vtool -show-build "$binary" | awk '$1 == "minos" && !seen++ {print $2}')
if [[ ! $min_macos =~ ^[0-9]+(\.[0-9]+){1,2}$ ]]; then
    printf 'Could not read minimum macOS version from: %s\n' "$binary" >&2
    exit 1
fi

stage=$(mktemp -d "${out:?}/.Tempest.app.XXXXXX")
cleanup() {
    if [[ -d ${stage:?} ]]; then
        rm -rf -- "${stage:?}"
    fi
}
trap cleanup EXIT
app="$stage/Tempest.app"
mkdir -p -- "$app/Contents/MacOS" "$app/Contents/Resources"
cp -p -- "$binary" "$app/Contents/MacOS/tempest"
scripts/make-icon.sh "$stage/icon"
cp -- "$stage/icon/AppIcon.icns" "$app/Contents/Resources/AppIcon.icns"
sed -e "s/__VERSION__/$version/g" -e "s/__MIN_MACOS__/$min_macos/g" \
    crates/tempest/bundle-info.plist > "$app/Contents/Info.plist"
/usr/bin/plutil -lint "$app/Contents/Info.plist"
/usr/bin/codesign --force --sign - --timestamp=none "$app"
/usr/bin/codesign --verify --strict "$app"

if [[ -e $previous || -L $previous ]]; then
    printf 'Previous bundle still exists: %s\n' "$previous" >&2
    exit 1
fi
if [[ -e $destination || -L $destination ]]; then
    mv -- "$destination" "$previous"
fi
if mv -- "$app" "$destination"; then
    if [[ -e $previous || -L $previous ]]; then
        rm -rf -- "${previous:?}"
    fi
else
    status=$?
    if [[ -e $previous || -L $previous ]]; then
        mv -- "$previous" "$destination"
    fi
    exit "$status"
fi
printf '%s\n' "$destination"

#!/usr/bin/env bash
set -euo pipefail

if [[ $# -ne 1 || -z $1 ]]; then
    echo 'Usage: scripts/make-icon.sh <out-dir>' >&2
    exit 2
fi

mkdir -p -- "$1"
out=$(cd -- "$1" && pwd -P)
cd "$(dirname "$0")/.."

if [[ -L $out/AppIcon.icns ]]; then
    printf 'Icon output is a symlink: %s\n' "$out/AppIcon.icns" >&2
    exit 1
fi
stage=$(mktemp -d "${out:?}/.AppIcon.XXXXXX")
cleanup() {
    if [[ -d ${stage:?} ]]; then
        rm -rf -- "${stage:?}"
    fi
}
trap cleanup EXIT
iconset="$stage/AppIcon.iconset"
mkdir -- "$iconset"
svg=crates/tempest-ui/assets/brand/tempest-app-icon.svg

write_icon() {
    local px=$1 png=$2 actual
    /usr/bin/sips -s format png -z "$px" "$px" "$svg" --out "$png" >/dev/null
    actual=$(/usr/bin/sips -g pixelWidth -g pixelHeight "$png" |
        awk '/pixelWidth:/{width=$2} /pixelHeight:/{height=$2} END{print width "x" height}')
    if [[ $actual != "${px}x${px}" ]]; then
        printf 'Expected %sx%s, got %s: %s\n' "$px" "$px" "$actual" "$png" >&2
        exit 1
    fi
}

for size in 16 32 128 256 512; do
    write_icon "$size" "$iconset/icon_${size}x${size}.png"
    write_icon "$((size * 2))" "$iconset/icon_${size}x${size}@2x.png"
done
/usr/bin/iconutil -c icns -o "$out/AppIcon.icns" "$iconset"

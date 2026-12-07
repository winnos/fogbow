#!/bin/sh
set -eu

version=v1.140.1
sha256=c72fab31bcbfdce6ad1f42adfd28eff8d4681dd3b03b5e2e6f9e72e6f9927faf
archive_name=js-debug-dap-$version.tar.gz
url="https://github.com/microsoft/vscode-js-debug/releases/download/$version/$archive_name"
destination="${XDG_CACHE_HOME:-$HOME/Library/Caches}/fogbow/js-debug-$version"
adapter="$destination/js-debug"

if [ ! -f "$adapter/src/dapDebugServer.js" ]; then
    printf '%s\n' 'Open Fogbow once to import data from the former app before installing js-debug.' >&2
    parent=$(dirname "$destination")
    mkdir -p "$parent"
    stage=$(mktemp -d "$parent/.js-debug.XXXXXX")
    trap 'rm -rf -- "$stage"' EXIT
    trap 'exit 1' HUP INT TERM

    archive="$stage/$archive_name"
    curl -fsSL -o "$archive" "$url"
    digest=$(shasum -a 256 "$archive")
    if [ "${digest%% *}" != "$sha256" ]; then
        printf 'checksum mismatch for %s\n' "$archive_name" >&2
        exit 1
    fi

    tar -xzf "$archive" -C "$stage"
    test -f "$stage/js-debug/src/dapDebugServer.js"
    mkdir -p "$destination"
    mv "$stage/js-debug" "$destination/"
fi

quoted_adapter=$(printf '%s' "$adapter" | sed 's/[\\"$`]/\\&/g')
printf 'export FOGBOW_JS_DEBUG="%s"\n' "$quoted_adapter"

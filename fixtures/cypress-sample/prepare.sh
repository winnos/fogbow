#!/bin/sh
set -eu
cd "$(dirname "$0")"
cache=$(mktemp -d)
trap 'rm -rf "$cache"' EXIT
CYPRESS_INSTALL_BINARY=0 npm_config_cache="$cache" npm ci --ignore-scripts --no-audit --no-fund
test -x node_modules/.bin/cypress

#!/bin/sh
set -eu
cd "$(dirname "$0")"
cache=$(mktemp -d)
trap 'rm -rf "$cache"' EXIT
unset PLAYWRIGHT_BROWSERS_PATH
PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD=1 npm_config_cache="$cache" npm ci --ignore-scripts --no-audit --no-fund
node_modules/.bin/playwright --version

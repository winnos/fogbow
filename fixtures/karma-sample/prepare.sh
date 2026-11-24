#!/bin/sh
set -eu
cd "$(dirname "$0")"
cache=$(mktemp -d)
trap 'rm -rf "$cache"' EXIT
npm_config_cache="$cache" npm ci --ignore-scripts --no-audit --no-fund
node_modules/.bin/karma --version

#!/bin/sh
set -eu
cd "$(dirname "$0")"
# npm 10.9.9 crashes resolving Vitest's optional peers without this flag.
npm ci --ignore-scripts --no-audit --no-fund --legacy-peer-deps
node_modules/.bin/vitest --version

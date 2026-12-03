#!/bin/sh
set -eu

cd "$(dirname "$0")/.."
adapter_env=$(scripts/prepare-js-debug.sh)
eval "$adapter_env"

# Accept a cargo command prefix for shared build environments.
if [ "$#" -eq 0 ]; then
    set -- cargo
fi
exec "$@" test -p tempest-dap --test dap real_browser -- --ignored --nocapture

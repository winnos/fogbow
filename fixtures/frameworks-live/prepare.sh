#!/bin/sh
set -eu
cd "$(dirname "$0")"

free_kib=$(df -kP . | awk 'NR == 2 {print $4}')
if [ "${free_kib:-0}" -lt 13107200 ]; then
    echo "Framework fixture preparation requires at least 12.5 GiB free." >&2
    exit 1
fi
export npm_config_cache="$PWD/npm-cache"

for project in vue angular svelte; do
    npm ci --prefix "$project" --ignore-scripts --no-audit --no-fund
done

for contract in 'vue vue-language-server @vue/language-server' \
    'angular ngserver @angular/language-server' \
    'svelte svelteserver svelte-language-server'; do
    set -- $contract
    test -x "$1/node_modules/.bin/$2"
    printf '%s ' "$2"
    node -p 'require(process.argv[1]).version' "./$1/node_modules/$3/package.json"
done

npm view @vue/language-server version

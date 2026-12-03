#!/bin/sh
set -eu

case $1 in
    "$PWD"/*) input=${1#"$PWD"/} ;;
    *) input=$1 ;;
esac

printf 'Checking %s\n' "$input"
if /usr/bin/grep -q FAIL "$1"; then
    printf '%s:1:1: The input contains FAIL\n' "$input" >&2
    exit 1
fi
if [ "$#" -gt 1 ]; then
    printf '.banner { color: #3569aa; }\n' > "$2"
    printf 'Wrote %s\n' "$2"
fi

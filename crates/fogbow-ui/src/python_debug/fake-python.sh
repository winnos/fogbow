#!/bin/sh
set -eu
root=${0%/*/*/*}
test "$1" = -I
case "$2" in
    -m)
        test "$3" = debugpy.adapter
        exec /usr/bin/python3 -I "$root/fake_debugpy_adapter.py" "$root" "$(/bin/cat "$root/debugpy-mode")"
        ;;
    -c)
        printf '%s\n' "$PWD" > "$root/debugpy-probe"
        if test -f "$root/debugpy-probe-sleeps"; then
            printf '%s\n' "$$" > "$root/debugpy-probe-pid"
            exec /bin/sleep 60
        fi
        if test -f "$root/debugpy-probe-passes"; then
            printf '1\n'
            exit 0
        fi
        exec /usr/bin/python3 -I -S -c "$3"
        ;;
esac
printf '%s\n' "$$" > "$root/bridge"
exec /usr/bin/python3 "$@"

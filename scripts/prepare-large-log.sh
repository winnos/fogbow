#!/bin/sh
# Build the reproducible worst-case Git Log history without network access.
set -eu
cd "$(dirname "$0")/.."
target=fixtures/large-log
count=100000
pin=7fa20df5d4cf0c127525d3d75a09d072587cf60b

fixture_git() {
    env -i PATH="$PATH" GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null \
        git -C "$target" "$@"
}

if ! mkdir "$target" 2>/dev/null; then
    echo "refusing to overwrite or unable to create $target" >&2
    exit 1
fi
trap 'find "$target" -depth -delete' EXIT
trap 'exit 1' HUP INT TERM

fixture_git init -q --template= --initial-branch=main --object-format=sha1
fixture_git config --local core.excludesFile /dev/null
fixture_git config --local gc.auto 0
fixture_git config --local maintenance.auto false

stream=$(mktemp "$target/.git/fast-import.XXXXXXXX")
python3 -I - "$count" >"$stream" <<'PY'
import sys

count = int(sys.argv[1])
print("feature done")
for number in range(1, count + 1):
    side = number % 50 == 49
    merge = number % 50 == 0
    branch = "side" if side else "main"
    author = (number - 1) % 37 + 1
    identity = f"Author {author:02} <author{author:02}@example.invalid>"
    date = f"{1_700_000_000 + number} +0000"
    subject = f"{'Merge side branch' if merge else 'Update log fixture'} {number:06}"
    contents = f"# Git Log fixture\n\nRevision {number:06}"
    # Replace the side ref at each fork. Its previous tip is already on main.
    if side:
        print("reset refs/heads/side\n")
    print(f"commit refs/heads/{branch}\nmark :{number}")
    print(f"author {identity} {date}\ncommitter {identity} {date}")
    print(f"data {len(subject)}\n{subject}")
    if number > 1:
        print(f"from :{number - (2 if side or merge else 1)}")
    if merge:
        print(f"merge :{number - 1}")
    print(f"M 100644 inline README.md\ndata {len(contents)}\n{contents}\n")
print("done")
PY
fixture_git fast-import --quiet <"$stream"
rm "$stream"
fixture_git reset --quiet --hard HEAD

for graph in "$target"/.git/objects/info/commit-graph*; do
    if [ -e "$graph" ] || [ -L "$graph" ]; then
        echo "unexpected commit graph: $graph" >&2
        exit 1
    fi
done
head=$(fixture_git rev-parse --verify HEAD)
if [ "$head" != "$pin" ] || [ "$(fixture_git rev-list --count --all)" != "$count" ]; then
    echo "fixture verification failed for HEAD $head" >&2
    exit 1
fi
trap - EXIT
echo "fixture prepared: $target ($count commits, HEAD $head)"

#!/bin/sh
# Reproduce the all-untracked workload without the source folder or network.
set -eu
cd "$(dirname "$0")/.."
target=fixtures/large-untracked
file_count=27600

fixture_git() {
    env -i PATH="$PATH" GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null \
        GIT_AUTHOR_DATE=2026-11-30T00:00:00Z GIT_COMMITTER_DATE=2026-11-30T00:00:00Z \
        git "$@"
}

if [ -e "$target" ] || [ -L "$target" ]; then
    if [ ! -L "$target" ] && [ -d "$target/.git" ] && [ -f "$target/plans/README.md" ] &&
        [ "$(fixture_git -C "$target" rev-parse --verify HEAD)" = "90c0f23fd2c905750b965039f05e0ebb7efaee99" ]; then
        if [ ! -f "$target/.git/tempest-fixture.sha256" ]; then
            echo "fixture manifest missing: move $target aside and rerun this script" >&2
            exit 1
        fi
        echo "fixture already prepared: $target"
        exit 0
    fi
    echo "refusing to overwrite $target" >&2
    exit 1
fi

staging=$(mktemp -d "$target.XXXXXXXX")
trap 'find "$staging" -depth -delete 2>/dev/null || true' EXIT
trap 'exit 1' HUP INT TERM
python3 -I - "$staging" "$file_count" <<'PY'
import os
import random
import sys

root = sys.argv[1]
rng = random.Random(261130)
FILES = int(sys.argv[2])
DIRS = 6800
MAX_DEPTH = 11
base = os.path.join("plans", "261130-0000-audio-import", "reports")

# Extension mix and size quantiles (bytes) measured on the reported folder.
mix = [
    ("log", 6741, [1207, 23810, 277136, 6496459]),
    ("json", 4974, [804, 71331, 1500836, 3462171]),
    ("png", 3244, [102695, 243427, 498729, 1060878]),
    ("jpg", 2197, [660707, 1086605, 3042922, 3777775]),
    ("webp", 1740, [12914, 59982, 105012, 187184]),
    ("txt", 1550, [14370, 57798, 143125, 304364]),
    ("md", 1501, [11328, 26423, 239578, 1652932]),
    ("ts", 736, [2654, 14050, 28721, 49662]),
    ("jpeg", 543, [22881, 39786, 52915, 57884]),
    ("zip", 361, [1227387, 3937607, 4552763, 12015775]),
    ("py", 348, [3000, 12000, 30000, 60000]),
    ("mjs", 260, [3000, 12000, 30000, 60000]),
    ("tsx", 192, [3000, 12000, 30000, 60000]),
    ("sh", 118, [800, 3000, 9000, 20000]),
]
MAGIC = {
    "png": b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR",
    "jpg": b"\xff\xd8\xff\xe0\x00\x10JFIF\x00",
    "jpeg": b"\xff\xd8\xff\xe0\x00\x10JFIF\x00",
    "webp": b"RIFF\x00\x00\x00\x00WEBPVP8 ",
    "zip": b"PK\x03\x04\x14\x00\x00\x00\x08\x00",
}

def size_for(q):
    r = rng.random()
    if r < 0.5:
        return rng.randint(max(1, q[0] // 4), q[0])
    if r < 0.9:
        return rng.randint(q[0], q[1])
    if r < 0.99:
        return rng.randint(q[1], q[2])
    return rng.randint(q[2], q[3])

LINE = {
    "log": "2026-11-12T10:{m:02d}:{s:02d}.123Z INFO worker[{n}] imported episode {n} status=ok bytes={b}\n",
    "json": '  {{"id": {n}, "episode": "ep-{n}", "status": "ok", "bytes": {b}}},\n',
    "txt": "Evidence line {n}: request {b} answered 200 in {m} ms\n",
    "md": "- step {n}: checked {b} items, {m} ms, result ok\n",
    "ts": "export const value{n} = {b}; // check {m}\n",
    "tsx": "export const Item{n} = () => <div data-n={{{n}}}>{b}</div>;\n",
    "py": "value_{n} = {b}  # check {m}\n",
    "mjs": "export const value{n} = {b}; // check {m}\n",
    "sh": "echo step {n} {b} # {m}\n",
}

TEXT = {
    ext: "".join(
        line.format(n=i, b=i * 37 % 99991, m=i % 60, s=i % 60) for i in range(400)
    ).encode()
    for ext, line in LINE.items()
}

def write_file(path, ext, size):
    with open(path, "wb") as f:
        if ext in MAGIC:
            f.write(MAGIC[ext])
            f.truncate(max(size, len(MAGIC[ext])))  # sparse tail of zeros
            return
        chunk = TEXT[ext]
        if ext == "json":
            chunk = b"[\n" + chunk + b"  {}\n]\n"
        written = 0
        while written < size:
            piece = chunk[: size - written]
            f.write(piece)
            written += len(piece)

# Directory tree: a few top-level folders, then grow under reports/ to DIRS.
dirs = [".claude", "plans"]
for d in ["261001-0900-setup", "261005-1200-design", "261008-1500-api", "261010-0800-ops", "261011-1800-notes"]:
    dirs.append(os.path.join("plans", d))
dirs += [os.path.dirname(base), base]
depth = {d: d.count(os.sep) + 1 for d in dirs}
growable = [base]
for i in range(270):
    d = os.path.join(base, f"evidence-{i:03d}-261{100 + i % 30:03d}")
    dirs.append(d)
    depth[d] = depth[base] + 1
    growable.append(d)
while len(dirs) < DIRS:
    parent = rng.choice(growable[-1500:] if rng.random() < 0.6 else growable)
    if depth[parent] >= MAX_DEPTH:
        continue
    name = rng.choice(["checks", "logs", "screens", "traces", "final", "candidate", "screencast", "run", "case"])
    d = os.path.join(parent, f"{name}-{len(dirs):05d}")
    dirs.append(d)
    depth[d] = depth[parent] + 1
    growable.append(d)
for d in dirs:
    os.makedirs(os.path.join(root, d), exist_ok=True)

# A few very wide directories (200-430 entries) like the real one, the rest spread out.
wide = [base] + rng.sample(dirs[10:], 9)
targets = []
for w, n in zip(wide, [400, 427, 225, 219, 210, 193, 193, 187, 180, 170]):
    targets += [w] * n
deep_dirs = [d for d in dirs if d.startswith(base)]
while len(targets) < FILES - 10:
    targets.append(rng.choice(deep_dirs))
exts = []
for ext, count, _ in mix:
    exts += [ext] * count
rng.shuffle(exts)
quant = {ext: q for ext, _, q in mix}
for i, d in enumerate(targets):
    ext = exts[i % len(exts)]
    write_file(os.path.join(root, d, f"f{i:05d}.{ext}"), ext, size_for(quant[ext]))

# Root-level stragglers (no tsconfig/package.json at the root, matching the report).
for name, ext in [(".claude/settings.local.json", "json"), ("plans/README.md", "md")]:
    write_file(os.path.join(root, name), ext, 600)
for i, d in enumerate(rng.sample(deep_dirs, 8)):
    write_file(os.path.join(root, d, "tsconfig.json"), "json", 300)
PY

fixture_git -C "$staging" init -q --template= --initial-branch=main --object-format=sha1
fixture_git -C "$staging" config --local core.excludesFile /dev/null
fixture_git -C "$staging" -c user.name=Fixture -c user.email=fixture@example.invalid \
    commit -q --allow-empty -m "empty"
python3 -I - "$staging" "$target" <<'PY'
from pathlib import Path
import runpy
import sys

staging, target = map(Path, sys.argv[1:])
perf = runpy.run_path("scripts/perf.py")
digest = perf["large_untracked_manifest"](staging)
(staging / perf["LARGE_UNTRACKED_MANIFEST"]).write_text(digest + "\n")
staging.rename(target)
PY
echo "fixture prepared: $target ($file_count untracked files)"

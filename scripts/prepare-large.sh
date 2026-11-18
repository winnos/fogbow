#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
python3 - <<'PY'
from pathlib import Path
import os
import subprocess

url = 'https://github.com/microsoft/TypeScript'
tag = 'v5.9.3'
commit = 'c63de15a992d37f0d6cec03ac7631872838602cb'
root = Path('fixtures/large/TypeScript')
if not root.exists():
    root.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run(['git', 'clone', '--depth', '1', '--branch', tag, url, str(root)], check=True)
actual = subprocess.check_output(['git', '-C', str(root), 'rev-parse', 'HEAD'], text=True).strip()
if actual != commit:
    raise SystemExit(f'fixture pin mismatch: expected {commit}, got {actual}')
if subprocess.check_output(['git', '-C', str(root), 'status', '--porcelain'], text=True):
    raise SystemExit('large fixture is modified; restore it before measuring')
files = []
directories = 0
largest_dir = ('', 0)
for directory, dirs, names in os.walk(root):
    dirs[:] = sorted(d for d in dirs if d != '.git')
    directories += len(dirs)
    count = len(dirs) + len(names)
    relative = str(Path(directory).relative_to(root))
    if count > largest_dir[1]:
        largest_dir = (relative, count)
    files.extend(Path(directory) / name for name in names)
print(f'tag={tag}\ncommit={actual}\nfiles={len(files)}\ndirectories={directories}')
print(f'largest_directory={largest_dir[0]} direct_entries={largest_dir[1]}')
checker = root / 'src/compiler/checker.ts'
print(f'checker.ts bytes={checker.stat().st_size} lines={len(checker.read_bytes().splitlines())}')
for path in sorted(files, key=lambda p: p.stat().st_size, reverse=True):
    try:
        text = path.read_text(encoding='utf-8')
    except UnicodeError:
        continue
    if '\0' not in text:
        print(f'largest_text={path.relative_to(root)} bytes={path.stat().st_size} lines={len(text.splitlines())}')
        break
if len(files) < 50000 or largest_dir[1] < 10000:
    print('FINDING: fixture below approved expectation; user chooses whether to retain it')
PY

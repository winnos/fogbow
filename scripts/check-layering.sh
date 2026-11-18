#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
python3 - <<'PY'
from pathlib import Path
import subprocess
import sys

errors = []
for package in ['tempest-text', 'tempest-syntax', 'tempest-lsp', 'tempest-project']:
    tree = subprocess.check_output(['cargo', 'tree', '--locked', '--target', 'all', '--prefix', 'none', '--edges', 'normal,build,dev', '-p', package], text=True)
    names = {line.split()[0] for line in tree.splitlines() if line.strip()}
    forbidden = sorted(name for name in names if name.startswith('gpui'))
    if forbidden:
        errors.append(f'{package}: forbidden GUI dependencies: {", ".join(forbidden)}')
    if package == 'tempest-lsp':
        for name in ['tempest-ui', 'tempest-syntax']:
            if name in names:
                errors.append(f'{package}: forbidden dependency: {name}')
state = Path('crates/tempest-ui/src/state')
if not state.is_dir():
    errors.append(f'missing state directory: {state}')
else:
    for path in sorted(state.rglob('*')):
        if path.is_file():
            for number, line in enumerate(path.read_text().splitlines(), 1):
                if 'gpui' in line:
                    errors.append(f'{path}:{number}: forbidden GUI reference')
if errors:
    print('\n'.join(errors), file=sys.stderr)
    sys.exit(1)
print('layering ok')
PY

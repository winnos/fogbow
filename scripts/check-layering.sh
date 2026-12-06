#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
python3 - <<'PY'
from pathlib import Path
import json
import re
import subprocess
import sys

errors = []
for package in [
    'tempest-text', 'tempest-syntax', 'tempest-lsp', 'tempest-project', 'tempest-format',
    'tempest-process', 'tempest-diff', 'tempest-git', 'tempest-history', 'tempest-run',
    'tempest-dap', 'tempest-test', 'tempest-audit', 'tempest-http',
    'tempest-emmet', 'tempest-bookmarks', 'tempest-todo',
    'tempest-resolve', 'tempest-npm', 'tempest-watchers', 'tempest-scopes',
    'tempest-frameworks', 'tempest-scaffold',
    'tempest-cssmodules', 'tempest-langlevel',
    'tempest-interpreter', 'tempest-preview', 'tempest-runany', 'tempest-db',
    'tempest-plugins', 'tempest-json',
    'tempest-python',
    'tempest-agent',
]:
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
    # A data field named gpui is harmless; toolkit imports and paths are not.
    # Resolve referenced crate aliases as well, so renaming a GUI dependency or
    # importing a crate that brings it transitively does not bypass the boundary.
    metadata = json.loads(subprocess.check_output(
        ['cargo', 'metadata', '--locked', '--offline', '--format-version', '1'], text=True))
    packages = {package['id']: package for package in metadata['packages']}
    nodes = {node['id']: node for node in metadata['resolve']['nodes']}
    ui = next(package for package in metadata['packages'] if package['name'] == 'tempest-ui')
    def gui_closure(package_id, seen=None):
        seen = set() if seen is None else seen
        if package_id in seen:
            return []
        seen.add(package_id)
        names = [packages[package_id]['name']] if packages[package_id]['name'].startswith('gpui') else []
        for dependency in nodes[package_id]['deps']:
            names.extend(gui_closure(dependency['pkg'], seen))
        return names
    forbidden_dependencies = {
        dependency['name']: sorted(set(gui_closure(dependency['pkg'])))
        for dependency in nodes[ui['id']]['deps']
    }
    for path in sorted(state.rglob('*.rs')):
        source = path.read_text()
        # Ignore comments and strings, including serde keys, without moving lines.
        source = re.sub(r'//[^\n]*|/\*.*?\*/|r(#+)?".*?"\1|"(?:\\.|[^"\\])*"',
                        lambda match: '\n' * match[0].count('\n') + ' ', source, flags=re.S)
        imports = list(re.finditer(r'\buse\s+([^;]+);', source))
        gui_paths = list(re.finditer(r'\bgpui\w*\s*::|\bextern\s+crate\s+gpui\w*\b', source))
        gui_paths.extend(match for match in imports if re.search(r'\bgpui\w*\b', match[1]))
        for match in gui_paths:
            number = source.count('\n', 0, match.start()) + 1
            errors.append(f'{path}:{number}: forbidden GUI import or path')
        for alias, names in forbidden_dependencies.items():
            alias_pattern = r'\b' + re.escape(alias) + r'\b'
            referenced = re.search(alias_pattern + r'\s*::|\bextern\s+crate\s+' + alias_pattern, source)
            referenced = referenced or any(re.search(alias_pattern, match[1]) for match in imports)
            if names and referenced:
                errors.append(f'{path}: {alias} has forbidden GUI dependencies: {", ".join(names)}')
if errors:
    print('\n'.join(errors), file=sys.stderr)
    sys.exit(1)
print('layering ok')
PY

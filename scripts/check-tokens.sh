#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
python3 - <<'PYTHON'
from pathlib import Path
import json
import re
import sys

root = Path('crates/tempest-ui/src')
adapter = root / 'theme_adapter.rs'
state_theme = root / 'state/theme'
errors = []
if not adapter.is_file():
    errors.append(f'missing token conversion boundary: {adapter}')
if not state_theme.is_dir():
    errors.append(f'missing token data boundary: {state_theme}')

# Audited on gpui-pre / gpui-pre-macros =0.3.12: styled.rs, styles.rs.
# Only px/rems-backed suffixes are listed; auto/full/fractions and flex_1
# remain layout operations. Rounded-full is a baked 9999px radius.
box_prefixes = ['m', 'mt', 'mb', 'my', 'mx', 'ml', 'mr', 'p', 'pt', 'pb', 'px', 'py', 'pl', 'pr', 'inset', 'top', 'bottom', 'left', 'right', 'w', 'h', 'size', 'min_size', 'min_w', 'min_h', 'max_size', 'max_w', 'max_h', 'gap', 'gap_x', 'gap_y']
box_suffixes = ['0', '0p5', '1', '1p5', '2', '2p5', '3', '3p5', '4', '5', '6', '7', '8', '9', '10', '11', '12', '16', '20', '24', '32', '40', '48', '56', '64', '72', '80', '96', '112', '128', 'px']
corner_prefixes = ['rounded', 'rounded_t', 'rounded_b', 'rounded_r', 'rounded_l', 'rounded_tl', 'rounded_tr', 'rounded_bl', 'rounded_br']
corner_suffixes = ['none', 'xs', 'sm', 'md', 'lg', 'xl', '2xl', '3xl', 'full']
border_prefixes = ['border', 'border_t', 'border_b', 'border_r', 'border_l', 'border_x', 'border_y']
border_suffixes = ['0', '1', '2', '3', '4', '5', '6', '7', '8', '9', '10', '11', '12', '16', '20', '24', '32']
banned_methods = {f'{prefix}{negative}_{suffix}'
                  for prefix in box_prefixes for suffix in box_suffixes for negative in ['', '_neg']}
banned_methods |= {f'{prefix}_{suffix}' for prefix in corner_prefixes for suffix in corner_suffixes}
banned_methods |= {f'{prefix}_{suffix}' for prefix in border_prefixes for suffix in border_suffixes}
banned_methods |= {'text_xs', 'text_sm', 'text_base', 'text_lg', 'text_xl', 'text_2xl', 'text_3xl',
                   'underline', 'line_through', 'text_decoration_0', 'text_decoration_1', 'text_decoration_2',
                   'text_decoration_4', 'text_decoration_8', 'debug', 'debug_below',
                   'shadow_2xs', 'shadow_xs', 'shadow_sm', 'shadow_md', 'shadow_lg', 'shadow_xl', 'shadow_2xl'}
scales = json.loads(Path('crates/tempest-ui/theme/scales.json').read_text())
families = [scales['font']['ui']['gpui'], scales['font']['code']['family'], *scales['font']['code']['fallback']]
patterns = [
    ('literal colour', r'#[0-9a-fA-F]{6}(?:[0-9a-fA-F]{2})?\b|\b0x[0-9a-fA-F]{6}(?:[0-9a-fA-F]{2})?\b'),
    ('colour constructor / opacity', r'\b(?:rgb|rgba|hsla|black|white|red|green|blue|yellow|transparent_black|transparent_white|opaque_grey|opacity)\s*\('),
    ('literal length', r'\b(?:px|rems|Pixels|Rems)\s*\(\s*[-+]?\s*(?:[0-9]|\.[0-9])'),
    ('baked style shorthand', r'\b(?:' + '|'.join(sorted(banned_methods)) + r')\s*\('),
    ('font family literal', r'"(?:' + '|'.join(re.escape(family) for family in families) + r')"|\b(?:font|font_family)\s*\(\s*"'),
    ('lint suppression outside adapter', r'#\s*!?\s*\[\s*(?:allow|expect)\s*\([^]]*disallowed_methods'),
]
for directory in [root, Path('crates/tempest/src')]:
    for path in sorted(directory.rglob('*.rs')):
        if path == adapter or state_theme in path.parents:
            continue
        # Preserve strings for literal checks; discard comments without moving lines.
        source = re.sub(r'"(?:\\.|[^"\\])*"|//[^\n]*|/\*.*?\*/',
                        lambda match: match[0] if match[0].startswith('"') else '\n' * match[0].count('\n') + ' ',
                        path.read_text(), flags=re.S)
        for label, pattern in patterns:
            for match in re.finditer(pattern, source):
                line = source.count('\n', 0, match.start()) + 1
                errors.append(f'{path}:{line}: {label}: {match[0]}')
if errors:
    print('\n'.join(errors), file=sys.stderr)
    sys.exit(1)
print('tokens ok')
PYTHON

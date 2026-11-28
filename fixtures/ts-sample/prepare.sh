#!/bin/sh
set -eu
cd "$(dirname "$0")"
npm install --ignore-scripts --no-audit --no-fund
mkdir -p perf stress
cp node_modules/typescript/lib/typescript.js perf/typescript.js
python3 - <<'PY'
from pathlib import Path
for index in range(5000):
    (Path('stress') / f'entry-{index:05}.ts').write_text(f'export const value = {index};\n')
PY
cmp node_modules/typescript/lib/typescript.js perf/typescript.js
node_modules/.bin/typescript-language-server --version
wc -l perf/typescript.js
shasum -a 256 node_modules/typescript/lib/typescript.js perf/typescript.js
find stress -type f | wc -l
cp node_modules/plotly.js-dist-min/plotly.min.js perf/min.js
python3 - <<'PYTHON'
from pathlib import Path
source = Path('perf/typescript.js').read_bytes()
with Path('perf/huge.js').open('wb') as output:
    while output.tell() <= 24 * 1024 * 1024:
        output.write(source)
minimum = Path('perf/min.js').read_bytes()
longest = max(map(len, minimum.splitlines()))
assert len(minimum) >= 3_000_000 and longest >= 1_000_000
print(f'min.js bytes={len(minimum)} longest_line_bytes={longest}')
print(f'huge.js bytes={Path("perf/huge.js").stat().st_size}')
PYTHON
cmp node_modules/plotly.js-dist-min/plotly.min.js perf/min.js
shasum -a 256 perf/min.js perf/huge.js
npm ci --prefix ../eslint-flat --ignore-scripts --no-audit --no-fund
npm ci --prefix ../eslint-legacy --ignore-scripts --no-audit --no-fund

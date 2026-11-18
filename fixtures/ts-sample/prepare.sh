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

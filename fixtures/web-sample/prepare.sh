#!/bin/sh
set -eu
cd "$(dirname "$0")"

npm ci --ignore-scripts --no-audit --no-fund
npm ci --prefix ../tailwind-v3 --ignore-scripts --no-audit --no-fund
npm ci --prefix ../tailwind-v4 --ignore-scripts --no-audit --no-fund

for server in vscode-css-language-server vscode-html-language-server; do
    test -x "node_modules/.bin/$server"
    node -p "'$server ' + require('./node_modules/vscode-langservers-extracted/package.json').version"
done
node_modules/.bin/stylelint --version
for project in ../tailwind-v3 ../tailwind-v4; do
    (
        cd "$project"
        test -x node_modules/.bin/tailwindcss-language-server
        printf '%s tailwindcss-language-server ' "$(basename "$project")"
        node -p "require('./node_modules/@tailwindcss/language-server/package.json').version"
    )
done

python3 - <<'PY'
from pathlib import Path

perf = Path("perf")
perf.mkdir(exist_ok=True)
with (perf / "large.css").open("w") as css, (perf / "large.html").open("w") as html:
    html.write('<!doctype html>\n<html lang="en"><body>\n')
    for index in range(20_000):
        css.write(
            f".item-{index} {{ color: #369; background: rgb(24 60 120); "
            "border-color: hsl(210 50% 40%); outline-color: rebeccapurple; }\n"
        )
        html.write(f'<div class="item-{index}">Item {index}</div>\n')
    html.write("</body></html>\n")
PY

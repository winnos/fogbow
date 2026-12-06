#!/bin/sh
set -eu
cd "$(dirname "$0")"

uv venv --no-python-downloads .venv
uv pip install --python .venv/bin/python \
    basedpyright==1.31.4 ruff==0.12.10 debugpy==1.8.16 pytest==8.4.1

.venv/bin/basedpyright --version
.venv/bin/ruff --version
.venv/bin/python -I -m debugpy --version
.venv/bin/pytest --version

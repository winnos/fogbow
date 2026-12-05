# Python live fixtures

From the workspace root, run `fixtures/python-live/prepare.sh` once to install
the pinned tools into the ignored local `.venv`. Only preparation uses the
network. These tests are ignored by default and run against trusted temporary
projects. They do not install tools.

| Tool | Version | License |
| --- | --- | --- |
| basedpyright | 1.31.4 | MIT |
| Ruff | 0.12.10 | MIT |
| debugpy | 1.8.16 | MIT |
| pytest | 8.4.1 | MIT |

The basedpyright wheel resolved `nodejs-wheel-binaries` 24.19.0 (MIT) for this
run. The fixture used CPython 3.12.11 and uv 0.8.9.

```sh
cargo test --offline -p tempest-syntax --test grammar-compatibility -- --nocapture
cargo test --offline -p tempest-lsp --test python-live -- --ignored --nocapture
cargo test --offline -p tempest-dap --test debugpy-live -- --ignored --nocapture
(cd fixtures/python-live && uv run --offline --no-sync -m app)
(cd fixtures/python-live && uv run --offline --no-sync app.py)
```

## Grammar handles

| Grammar | Version | License | Language | Highlights |
| --- | --- | --- | --- | --- |
| Python | 0.25.0 | MIT | `LANGUAGE` | `HIGHLIGHTS_QUERY` |
| TOML | 0.7.0 | MIT | `LANGUAGE` | `HIGHLIGHTS_QUERY` |
| YAML | 0.7.2 | MIT | `LANGUAGE` | `HIGHLIGHTS_QUERY` |
| Markdown block | 0.5.4 | MIT | `LANGUAGE` | `HIGHLIGHT_QUERY_BLOCK` |
| Markdown inline (for reference) | 0.5.4 | MIT | `INLINE_LANGUAGE` | `HIGHLIGHT_QUERY_INLINE` |

## Verified contracts

### P0a grammars

```text
P0a Python: ABI 15, sample parsed: true, highlight query: compiled, missing node kinds: []
P0a TOML: ABI 14, sample parsed: true, highlight query: compiled, missing node kinds: []
P0a YAML: ABI 14, sample parsed: true, highlight query: compiled, missing node kinds: []
P0a Markdown block: ABI 15, sample parsed: true, highlight query: compiled, missing node kinds: []
```

### P0b Ruff

```text
P0b ruff server --stdio: exit status: 2; error: unexpected argument '--stdio' found

Usage: ruff server [OPTIONS]

For more information, try '--help'.
P0b ruff server: didOpen pushed F401
P0b Ruff quick fix includes inline edit: true
P0b ruff server: didChange pushed F401 at the new location
P0b Ruff formatting returned text edits
```

### P0c basedpyright

```text
P0c basedpyright didOpen pushed ["reportUnusedImport", "reportArgumentType"] before didChangeConfiguration
P0c basedpyright clean sample diagnostic count: 0
P0c basedpyright completion returned the expected result
P0c basedpyright hover returned the expected result
P0c basedpyright definition returned the expected result
P0c basedpyright process-group commands sampled during indexing: {"node -> (python3.12)", "python", "python -> node"}
P0c basedpyright workspace/configuration sections: {"basedpyright", "basedpyright.analysis", "python"}
```

The trusted process sample caught a Python process under Node. On the same
unused import, basedpyright reported `reportUnusedImport` and Ruff reported
`F401`.

#### Untrusted workspace checks

| Vector | Result |
| --- | --- |
| Root `.venv` auto-use | not run |
| `venvPath` in `[tool.basedpyright]` or `[tool.pyright]` in `pyproject.toml` | not run |
| `venvPath` in `pyrightconfig.json` | not run |
| Project `json.py` or `sitecustomize.py` import | not run |

These entries remain unverified. Under D3.8, basedpyright requires a trusted
folder. The trusted stdio contract cannot establish safety for untrusted folders.

### P0d debugpy

```text
P0d debugpy -I -m debugpy.adapter in a private cwd answered DAP initialize over stdio
P0d debugpy launcher shares adapter group: true; debuggee shares adapter group: false; debuggee has its own group: true
P0d debugpy launcher shares adapter session: true; debuggee shares adapter session: true
P0d disconnect terminateDebuggee reply success: Ok(Bool(true))
P0d after disconnect, EOF, SIGTERM and immediate SIGKILL: adapter reaped, launcher gone: true, debuggee gone: true
```

The adapter working directory has mode `0700`. The debuggee has a separate
process group within the adapter's session.
P19 needs the separate-group cleanup in F1. The probe exercised the shutdown
sequence through the adapter's raw stdio. It did not exercise a bridge or
disconnect-free shutdown.

### P0e uv

```text
  -m, --module
Hello, Tempest!
Hello, Tempest!
```

`uv run --offline --no-sync -m app` and `uv run --offline --no-sync app.py`
both exited 0.

### P17 pytest

pytest 8.4.1 loaded the staged Tempest reporter with `-p` and
`PYTHONPATH`. Its framed records and JSON report carried canonical file
paths, parameter IDs, outcomes, durations, source lines and failure text.
The probe used a `pytest.ini` above the Tempest project and ran both
cases. From a symlink to the project, the absolute node ID selected only
the case whose bracketed ID contained spaces and `::`. The selected case
failed as expected. The pinned version used the reporter's original hooks.

### P19 debugpy bridge

The pinned adapter accepted the launch-first DAP sequence through Tempest's
staged Unix socket bridge and stopped at the initial breakpoint. The launch
used a private adapter working directory even when the project contained a
`json.py` file. Disconnect and forced teardown removed the bridge, adapter,
launcher and debuggee.

Before `configurationDone`, debugpy has started the debuggee and deferred
the DAP process event. In this interval, both socket EOF and group SIGTERM
removed the debuggee after the bridge requested `terminateDebuggee`.

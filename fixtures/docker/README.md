# Docker fixtures

These offline fixtures use invented resource names and identifiers. The Engine response shapes follow the [Docker Engine API v1.47 reference](https://docs.docker.com/reference/api/engine/version/v1.47/).

| Fixture | Reference | Provenance |
| --- | --- | --- |
| `containers.json` | Engine API 1.47 | documented, not captured |
| `containers-compose.json` | Engine API 1.47 and Compose container labels | documented, not captured |
| `images.json` | Engine API 1.47 | documented, not captured |
| `networks.json` | Engine API 1.47 | documented, not captured |
| `volumes.json` | Engine API 1.47 | documented, not captured |
| `context-ls.jsonl` | Docker CLI 28.1.1 | shape checked against `docker context ls --format json` |
| `context-inspect-unix.json` | Docker CLI 28.1.1 | shape checked against `docker context inspect` |
| `context-inspect-tls.json` | Docker CLI 28.1.1 | documented, not captured |
| `container-inspect-plain.json` | Engine API 1.47 | documented, not captured |
| `container-inspect-tty.json` | Engine API 1.47 | documented, not captured |
| `pull-progress.jsonl` | Engine API 1.47 | documented, not captured |
| `pull-error.jsonl` | Engine API 1.47 | documented, not captured |
| `push-progress.jsonl` | Engine API 1.47 | documented, not captured |
| `config-auths.json` | Docker CLI credential configuration | documented with invented credentials |
| `config-helper.json` | Docker CLI credential configuration | documented with invented helper names |

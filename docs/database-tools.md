# Database tools

`tempest-db` is the GPUI-free backend for data sources, query consoles, editable
result grids, CSV and JSON transfer, and schema models. The application owns
the service and its Safe Mode switch. The crate has no database UI.

## Driver decision

| Engine | Pinned drivers |
| --- | --- |
| SQLite | `rusqlite =0.42.0`, with bundled SQLite, column metadata, hooks and tracing callbacks for verification |
| PostgreSQL | `tokio-postgres =0.7.18` and `tokio-postgres-rustls =0.14.0` |
| MySQL and MariaDB | `mysql_async =0.37.1`, with the minimal Rust, rustls, ring and TLS 1.2 features |

The per-engine drivers expose the cancellation APIs and column metadata the
console needs. SQLx 0.9 requires Rust 1.94, above the workspace minimum of 1.90.
SQLx 0.8.6 brings the MySQL driver's unresolved RSA advisory
`RUSTSEC-2023-0071`. Both SQLx versions lack public SQLite interrupt and
PostgreSQL cancel APIs.

The network drivers use rustls with ring and platform certificate roots. The
MySQL driver brings bundled certificate data in `webpki-roots =1.0.12` under an
exact CDLA-Permissive-2.0 licence exception. Its built-in roots are disabled at
runtime. MySQL connections use TCP because the driver's Unix socket preference
can otherwise reconnect to a path supplied by the server. The adapter uses one
driver connection per console session and leaves LOCAL INFILE disabled.

## Data sources and secrets

- `<project-root>/.tempest/data-sources.json` is a shared map keyed by source ID.
  Each entry has a display name and an engine (`sqlite`, `postgres` or `mysql`).
  SQLite entries provide a file path. Network entries can provide a host, port,
  database, username and TLS setting. A password key makes the shared file invalid.
- `<app-support>/db/<key>/data-sources.private.json` stores credentials for that
  project and user. A private username takes precedence over the shared one.
  Linked Git worktrees use the common Git directory for the key. On Unix, new
  private directories use mode 0700, and staged credential files use mode 0600
  before any secret is written. Publishing the private file is atomic.

The crate redacts secrets from debug output, reduces driver errors to fixed
messages or error codes, and emits no logs. The private store is file-based and
does not use an OS keychain.

Keep the `tokio_postgres` and `mysql_async` log targets at WARN or above.
Driver logging at lower levels can include SQL or server notices outside
Tempest's error redaction.

For network sources with no `tls` field, the exact host values `127.0.0.1`,
`::1`, and `localhost` default to `disable`. Other hosts and sources with
no host field default to `require`. Explicit `disable` or `require` wins.
`require` verifies the server certificate and hostname against platform roots
and refuses a plaintext fallback.

## Trust

The connection gate checks Safe Mode first, reloads the local project trust
store, then reads the selected source and its credentials. An untrusted project
cannot open even a local SQLite file. Relative SQLite paths resolve from the
canonical project root.

The gate also admits each dedicated connection used for schema inspection,
grid submit and table transfer. Each engine rechecks Safe Mode before opening
its connection. The network adapters obtain fresh admission for cancellation
sockets.

## Safe Mode

Enabling Safe Mode refuses new connections, closes active console sessions
and stops dedicated schema, grid submit and table transfer operations. An
interrupted import or submit rolls back work that has yet to commit. If a
caller-provided reader or writer is blocked, the transfer returns a Safe Mode
error after that I/O returns. Tempest closes network connections without
opening a cancellation socket. A query already running on a server can
continue there after Tempest closes the socket.

## Console, schema and transfer

A console splits scripts by dialect and executes statements in order. An error
or cancellation stops the script and marks the remaining statements skipped.
Results arrive through a lazy cursor. The schema model includes tables,
columns, primary keys, foreign keys and indexes. MySQL schema inspection is
scoped to the selected database.

Grid previews show the SQL and ordered bound values that submit will use.
Submit and table import use dedicated connections and transactions. CSV
distinguishes an unquoted empty field (NULL) from `""` (empty text).
JSON represents rows as objects in an array. Both formats represent binary
values as base64.

## Limits

- A session has one open result. Advancing to the next statement closes the
  previous result. Closing an unfinished network result attempts an admitted
  cancellation for read-only PostgreSQL results and for MySQL results.
  PostgreSQL drains potentially writing results before advancing. MySQL reads
  the primary connection after `KILL QUERY` to distinguish an interruption
  from a statement that completed. The MySQL cancel connection dials the same
  configured endpoint again. DNS changes or load balancers can route it to a
  different server, where connection IDs may refer to different sessions.
  If admission is refused, the session closes.
- An interrupted SQLite write can roll back its whole transaction. An
  interrupted SELECT can leave the transaction open, as can a statement error.
  Use the reported SQLite transaction state. SQLite grid submit and table
  import use a zero busy timeout and surface a conflicting lock immediately.
- Results are read-only unless Tempest can verify that every result column
  comes from one editable base table and that the result includes the full
  primary key. Expressions, joins, views, incomplete keys and unavailable
  metadata can make a result read-only. MySQL aliases retain the original
  column names for editing. MySQL table transfer uses names within the
  configured database.
- MySQL grid submit and table import require a transactional target table.
  Changes to MyISAM tables cannot roll back. For example, side effects from
  server-side triggers on a nontransactional table can survive a rollback.
- CSV and JSON import use the destination column types. A value in a typeless
  SQLite column can come back as text. Server-specific types and encodings
  can limit round trips.
- SSH tunnels and database engines outside SQLite, PostgreSQL, MySQL and
  MariaDB are outside the backend's scope.

## Tests

Run the default suite with `cargo test -p tempest-db`. It uses in-process SQLite
and test-owned `127.0.0.1` listeners for network admission and startup checks.
It does not require a database server.

The source logging check produces no output when it finds no logging calls.

```sh
grep -rnE '(^|[^A-Za-z0-9_])(tracing|log)::|(^|[^A-Za-z0-9_])(println|eprintln|print|eprint|dbg)!' crates/tempest-db/src
```

The default suite does not verify live PostgreSQL or MySQL execution, paging,
cancellation, grid submit, table transfer or schema inspection. It also does
not verify that MySQL refuses a plaintext fallback or that the MySQL
`KILL QUERY` side connection succeeds. The MySQL live suite has never been
executed for this implementation.

Both live suites require the ignored-test opt-in and a separate environment
flag. Use a disposable database. The data tests create and drop relations, and
the wrong-password tests require a server that enforces password authentication.

| Setting | PostgreSQL | MySQL or MariaDB |
| --- | --- | --- |
| Enable live tests (set to `1`) | `TEMPEST_DB_PG_LIVE` | `TEMPEST_DB_MYSQL_LIVE` |
| Host | `TEMPEST_DB_PG_HOST` | `TEMPEST_DB_MYSQL_HOST` |
| Port | `TEMPEST_DB_PG_PORT` | `TEMPEST_DB_MYSQL_PORT` |
| Database | `TEMPEST_DB_PG_DATABASE` | `TEMPEST_DB_MYSQL_DATABASE` |
| Username | `TEMPEST_DB_PG_USER` | `TEMPEST_DB_MYSQL_USER` |
| Password, if used | `TEMPEST_DB_PG_PASSWORD` | `TEMPEST_DB_MYSQL_PASSWORD` |
| TLS (`disable` or `require`) | `TEMPEST_DB_PG_TLS` | `TEMPEST_DB_MYSQL_TLS` |

After setting the connection variables for the selected database, run its suite.

```sh
TEMPEST_DB_PG_LIVE=1 cargo test -p tempest-db --test db live_postgres:: -- --ignored
TEMPEST_DB_MYSQL_LIVE=1 cargo test -p tempest-db --test db live_mysql:: -- --ignored
```

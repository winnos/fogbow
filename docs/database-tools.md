# Database tools

## Drivers

`tempest-db` uses rusqlite with bundled SQLite, tokio-postgres with
tokio-postgres-rustls for PostgreSQL, and mysql_async for MySQL and MariaDB.
The planned network adapters will use rustls with ring and platform roots,
matching Tempest's HTTP client and avoiding a system OpenSSL dependency. The
MySQL driver brings bundled root data with an exact licence exception.

The per-engine drivers support engine-level cancellation and expose metadata
for the query console. SQLx 0.9 requires Rust 1.94, above the workspace's
Rust 1.90 minimum. SQLx 0.8.6 brings an unresolved RSA advisory through its
MySQL driver. Both versions lack public SQLite interrupt and PostgreSQL cancel
APIs.

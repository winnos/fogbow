# HTTP client

`tempest-http` is the backend for running `.http` and `.rest` request files.
`parse` returns byte spans and per-request errors. `Session::run` selects a
named request, `run_at` selects a request by its index, and `run_all` runs a file
in order. The caller provides the project root, app-support directory and
environment name.

## Request files

```http
@base = https://example.invalid

### health
# @timeout 5
GET {{base}}/health HTTP/1.1
  ?verbose=true
Accept: application/json

> {%
client.test("status", () => client.assert(response.status === 200));
%}
```

- A `###` line separates requests and can name the next one. Before the body,
  `#` and `//` start comments.
- The request line takes a method, an HTTP or HTTPS URL and an optional
  `HTTP/1.1` or `HTTP/2`. A bare URL means GET. The methods are GET, POST,
  PUT, PATCH, DELETE, HEAD, OPTIONS and TRACE.
- Lines starting with `?` or `&` extend the query. Headers use `Name: value`.
  After the first blank line, the body runs to the next separator or the end
  of the file. Trailing blank body lines are trimmed.
- One `< ./path` body line includes a regular file, up to 64 MiB. The include
  resolves from the request file's directory and its canonical target must
  be inside a trusted project root.
- Directives are `# @name`, `# @no-log`, `# @no-redirect`, `# @timeout`
  and `# @connect-timeout`. Timeout values take seconds, with optional
  `s` or `ms` suffixes.
- Place an inline `< {% … %}` pre-request handler above the request line
  and an inline `> {% … %}` response handler after the body.

Response references, output redirection, WebSocket, GraphQL, gRPC, multipart
helpers and external handler files produce a typed parser error for the
affected request.

## Environments and resolution

The shared file is `<project-root>/.tempest/http-env.json`. The private file
is `<app-support>/http/<env-key>/http-env.private.json`. The key is the
SHA-256 of the canonical Git common directory, found from Git worktree
markers. Outside a repository it is the SHA-256 of the canonical project
root. Linked worktrees share the private environment.

Both files use an object of environment names whose values are objects
of variable names. Variables may be strings, numbers or booleans. Within an
environment, private values override shared values per variable. Missing
files contribute empty environments. The loader reports malformed files
with their paths and exposes the computed private path.

`{{name}}` resolves in this order.

1. Request variables set by the pre-request handler
2. Session globals
3. File variables declared with `@name = value`
4. Private environment variables
5. Shared environment variables

The built-ins are `{{$uuid}}` (UUID v4), `{{$timestamp}}` (Unix seconds)
and `{{$randomInt}}` (0 through 999). An unresolved request reports every
missing name and the private file path.

## Transport

`HttpClient::send` returns an `Exchange` with a bounded event channel and a
cloneable canceller. Events include warnings, `Redirected` with the status
and destination, `Head` with status, version and headers, `Body` chunks,
`Finished` with timings and byte count, and `Failed` with a typed error.
Drain the events before awaiting `Exchange::collected`. The collected body
keeps at most 16 MiB and indicates truncation while the stream continues
past that limit. The client forwards encoded bodies as received and adds no
`Accept-Encoding` header.

A `Session` returns a `RunHandle` immediately. Each request emits
`Started`, transport events, and then `Handled(HandlerOutcome)` after
`Finished`, or a typed failure. Later requests in a file still run after an
individual failure. Slow readers keep receiving the same ordered events.
Once the in-memory chunk queue fills, unread body chunks spill into an
unnamed temporary file that is closed when the reader catches up or drops
the run. Each spill file is limited to 16 MiB. Exceeding that limit ends the
exchange with `EventBufferFull` and records the retained response as
truncated unless `@no-log` is set. The runtime can finish a response and
save history while the handle remains unread. Dropping a handle cancels its work. Dropping the
client joins its private Tokio runtime thread.

The connect deadline defaults to 10 seconds and covers connection setup
through TLS. The idle deadline defaults to 60 seconds, applies while waiting
for the response head, and starts afresh for every body chunk. There is no
total request deadline. The timeout errors are `ConnectTimedOut` and
`IdleTimedOut`.

Redirects follow up to ten hops by default. A 303 becomes GET. A 301 or 302
becomes GET for POST. Those rewrites drop the body and its length, type and
transfer encoding headers. A 307 or 308 preserves the method and body.
When the origin changes, the client strips `Authorization`, `Cookie`,
`Proxy-Authorization`, a custom `Host` and the TLS client identity.
It also drops the custom CA and restores certificate verification.
HTTPS-to-HTTP redirects fail with `RedirectDowngrade`. The client drops
each intermediate redirect body before following the next hop.

## TLS and HTTP versions

The client uses `hyper` with `hyper-util` and `hyper-rustls`. It chooses
rustls's `ring` provider explicitly, and loads native certificate roots
once per client. A partial native-root load produces a warning event. The
approved dependency graph excludes AWS-LC and bundled roots.
The reqwest 0.13 rustls features would bring in
`rustls-platform-verifier`, whose all-target dependency graph includes
`webpki-root-certs`. That root bundle and `webpki-roots` use
CDLA-Permissive-2.0, which is outside the workspace license allowlist.

Each private environment may have a `$tls` object. It accepts `verify`
(default `true`), `ca` (a PEM trust bundle), and `clientCert` and
`clientKey` together (PEM client identity). Relative paths resolve beside
the private environment file. The shared environment rejects `$tls`.
Setting `verify: false` disables certificate validation and marks the
exchange insecure. TLS still checks the handshake signature.
The client reads the configured PEM files for each connection attempt and
uses their content hashes to detect rotations at the same paths.

The loopback probes observed HTTP/1.1 by default over cleartext, HTTP/2
with prior knowledge over cleartext, and HTTP/2 via ALPN when TLS offered
both protocols. Specify `HTTP/2` to use prior knowledge on cleartext or
offer only `h2` over TLS. Specify `HTTP/1.1` to restrict the connection to
HTTP/1.1.

## Handler sandbox

A handler runs in a fresh QuickJS runtime. The project must be trusted and
the session reloads that approval before each pre-request and response
block. A block-free request can run in an untrusted project.

| Block | Exposed surface |
| --- | --- |
| Both | `client.global.set/get/isEmpty/clear/clearAll` and `client.log`. Session globals persist across blocks as strings. |
| Pre-request | `request.variables.set/get` for this request. |
| Response | `response.status`, `response.headers.valueOf/valuesOf`, `response.contentType` with MIME type and charset, `response.body`, `response.truncated`, and `client.test` and `client.assert`. Tests run synchronous callbacks. |

JSON and `+json` bodies are parsed when complete and valid. Other bodies
are decoded using their declared charset when recognized, with lossy UTF-8
as the fallback. Invalid or partial JSON is available as text.

Handlers have no module loader, filesystem, network, process or environment
bindings, timers, shared memory or access to other responses. Built-ins
such as `JSON`, `Date` and `RegExp` run inside the engine. The same
one-second deadline covers script execution and draining promise jobs.
Each block has a 32 MiB heap, a 1 MiB stack and 64 KiB of captured log.
It can capture up to 1,000 tests with names up to 1 KiB. Session globals
and request variables each allow up to 256 keys and 1 MiB of combined
key and value data. Exceeding the test or variable limits produces a
typed `ScriptErrorKind::Limit`.

## History

History lives under `<app-support>/http-history/<project-key>/`, keyed by the
SHA-256 of the canonical project root. A single lock protects the versioned
`index.json`, metadata in `entries/<id>.json` and body bytes in `bodies/<id>`.
Directories use mode 0700 on Unix. Storage keeps the 50 most recent recorded
exchanges and up to 1 MiB of each stored response body. `@no-log` and
exchanges cancelled by the caller leave no history entry.
Each new metadata file is limited to 16 MiB. Stored header lists have a
1 MiB budget each and end in a `[truncated]` marker when clipped.

Credential headers (`Authorization`, `Proxy-Authorization`, `Cookie` and
`Set-Cookie`) are masked with `<redacted>`. Values from private
environments, session globals and request variables become `{{name}}`
placeholders. For normalized URLs whose secret spans cannot be mapped
precisely, history masks the whole URL. History also masks known credential
and tracked variable values in response bodies, headers and test results.
This includes form-encoded values that use `+` to represent spaces.
Handler logs are available in the live outcome only.

## cURL

Import parses one shell-quoted command into request text and preserves the
original command as comments. The comments mask credential headers and
values passed to `-u` or `-b`. The request text retains its credentials
so it can be run.

| Flags | Import behavior |
| --- | --- |
| `-X`, `--request`, `--url` | Set method and URL. |
| `-H`, `--header` | Add a header. |
| `-d`, `--data`, `--data-raw`, `--data-binary`, `--data-ascii` | Add inline data and imply POST. Repeated values join with `&`. Request bodies default to `application/x-www-form-urlencoded`. |
| `--json` | Append an inline fragment with no separator and default the content and accept headers to `application/json`. |
| `-G`, `--get`, `-I`, `--head` | Move data into the query or select HEAD. |
| `-u`, `--user`, `-A`, `--user-agent`, `-e`, `--referer`, `-b`, `--cookie` | Add Basic authorization, User-Agent, Referer or Cookie headers. |
| `-L`, `--location` | Follow redirects. When absent, import adds `@no-redirect`. |
| `-k`, `--insecure` | Add a comment pointing to the private environment's `$tls.verify`. |
| `-s`, `--silent`, `-S`, `--show-error`, `-v`, `--verbose`, `-i`, `--include`, `--compressed` | Ignore with a note. |

Unsupported flags, file arguments and bodies that cannot be represented
in the request dialect produce typed errors. Export takes the resolved
method, URL, headers, text body and redirect preference and produces a
shell-quoted command. It includes substituted private values, omits TLS
options, and writes no history or logs.

# Local preview server

`tempest-preview` serves a folder over HTTP/1 on IPv4 loopback and tells open pages to reload when files change. Call `PreviewServer::start` with the folder to serve and keep one server handle per canonical root. Dropping the handle closes the listener, ends connections and joins the HTTP thread. [Public API](../crates/tempest-preview/src/lib.rs)

## Address and port

`PORT_WINDOW` is 31500 through 31999. To compute `preferred_port`, take the SHA-256 digest of the canonical directory's platform-encoded path bytes, interpret the first eight bytes as a big-endian unsigned integer, take its remainder modulo 500 and add 31500. The server starts there and probes upward, wrapping from 31999 to 31500. It tries each port at most once.

A successful loopback connect within 50 ms or a bind that reports an address in use advances the probe. The connect check detects a foreign listener on a wildcard address before Tempest attempts to bind that port on loopback. The final bind still decides whether Tempest can take the slot. Exhausting the window returns `PreviewError::NoFreePort`. If the same slots are free, restarting the same root reuses its port.

The listener binds only `127.0.0.1`. Read the selected address with `PreviewServer::addr` or build a URL with `PreviewServer::url` using a root-relative UTF-8 path. URLs use `127.0.0.1` because `localhost` can resolve to IPv6 first and reach a different service.

## HTTP requests and responses

The server checks the host, origin and fetch metadata before dispatching the method and path.

| Request | Result |
| --- | --- |
| A missing, duplicate or mismatched `Host` | 421. The accepted values are `127.0.0.1:PORT` and `localhost:PORT` with the selected port. |
| `Origin` present and different from the request's HTTP origin | 403, even without fetch metadata. |
| `Sec-Fetch-Site` present with any value other than `same-origin` or `none` | 403, except for top-level navigation with `Sec-Fetch-Mode: navigate` and `Sec-Fetch-Dest: document`. This applies to same-site requests from another origin and to the reload endpoints. |
| A method other than GET or HEAD | 405 with `Allow: GET, HEAD`. |
| A target outside origin form, invalid percent encoding or invalid decoded UTF-8 | 400. |
| A decoded segment that is empty, equals `.` or `..`, or contains a slash, backslash or NUL | 400. Windows also rejects colons within segments. The root slash and a single trailing slash are valid delimiters. |
| A segment that starts with `.` | 404. The check also applies to the canonical path underneath the served root. |
| A path that is missing, unreadable, escapes the canonical root or resolves to an unsupported file type | 404. Symlinks to visible files within the root are allowed. The server checks the opened handle's path and file type before serving from it. |
| A directory without a trailing slash | 302 with `Cache-Control: no-store`. `Location` is a root-relative URL built by re-encoding each segment, appending a slash and preserving the original query string. |
| A directory with a trailing slash | Serve its eligible `index.html`, or 404 if it has none. |
| A regular file | 200. HEAD carries the GET headers and omits the body. |

Path resolution ignores the query string and decodes each path segment independently. Directories have no generated listing. File responses carry `Content-Type`, `Content-Length`, `Cache-Control: no-store` and `X-Content-Type-Options: nosniff`. The MIME type comes from the file extension and defaults to `application/octet-stream` for unrecognized extensions. The server adds `Cross-Origin-Resource-Policy: same-origin` to every response it handles and sends no CORS headers. Hyper can reject malformed HTTP framing before it reaches the handler.

`PreviewServer::start` works with untrusted roots. Serving files executes no project code in Tempest. Opening a served page can run the project's JavaScript in the browser. Cookies are shared by host across ports, so a page served on `127.0.0.1` may share cookies with other local services. The UI can gate the menu action if its trust policy requires it.

## Live reload

`GET /__tempest/reload` opens a `text/event-stream` response that starts with a comment. Each subsequent notification sends a `data:` field containing a JSON list of served-root-relative paths with slash separators. An empty list reloads everything, including when the watcher requests a rescan or a subscriber falls behind. Call `PreviewServer::notify_reload` to send a notification explicitly.

`GET /__tempest/reload.js` serves the built-in client. It opens an `EventSource` and reloads the page on a message. The `/__tempest/` prefix is reserved. Other paths under it return 404 even if a file exists there.

The server injects the script into HTML up to and including 16 MiB, before the last case-insensitive `</body>` tag or at the end if the tag is absent. GET and HEAD report the injected length. Non-HTML files and HTML larger than 16 MiB stream in 64 KiB chunks and preserve their original bytes.

If the closing body tag is omitted and an inline script contains a literal `</body>`, the reload client can be injected into that script and automatic reload may fail.

`PreviewServer::start` waits for the existing project watcher to register at the served folder. A parent folder's `.gitignore` has no effect on that watcher. A `.gitignore` at or below the served root and the watcher's `node_modules` exclusions still suppress reloads. Serve a build folder directly when the project root ignores it. Setup failures return `PreviewError::Watch`. Subsequent watcher errors arrive as `PreviewEvent::WatchFailed` on `PreviewServer::events`.

An SSE stream uses one of the browser's typically six HTTP/1 connections per origin. Several tabs on the same preview can occupy enough connections to delay other requests. Each server has its own port. The server supports full-file responses. Range requests, HTTPS and SPA fallback are outside its scope.

## Open in browser

Use `Platform::current` to select the host platform and `browser_command` to construct a `BrowserCommand`. The builder accepts HTTP and HTTPS URLs and passes the parsed URL as one argument. It reports invalid URLs, unsupported schemes and missing Linux openers as `BrowserError` variants. After validation, `program()` and `args()` provide read-only access to the launch parameters.

| Platform | Command |
| --- | --- |
| macOS | `/usr/bin/open -u <url>` |
| Linux | `xdg-open <url>`, resolved on the supplied PATH |
| Windows | `rundll32.exe url.dll,FileProtocolHandler <url>` |

Call `launch` to start the command detached with null standard streams. A background reaper waits for the opener to exit while the caller continues. The core leaves the opener running for as long as it needs.

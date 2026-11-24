# Project scaffold

`tempest-scaffold` is the Unix backend for generating a new project from an
official template. Call `catalogue()` to populate the template picker and
`start()` to run the selection.

The generator command is
`npm exec --yes --package=<package> --prefix=<path> -- <arguments>`.

| Template | Package major | Arguments after `--` |
| --- | --- | --- |
| React | `create-vite@9` | `create-vite <name> --template react-ts --no-interactive --no-immediate` (JavaScript uses `react`) |
| Vite | `create-vite@9` | `create-vite <name> --template vanilla-ts --no-interactive --no-immediate` (JavaScript uses `vanilla`) |
| Vue | `create-vue@3` | `create-vue <name> --ts` (JavaScript uses `--default`) |
| Angular | `@angular/cli@22` | `ng new <name> --defaults --interactive=false --skip-install --skip-git` (TypeScript only, with `NG_CLI_ANALYTICS=false`) |
| SvelteKit | `sv@1` | `sv create <name> --template minimal --types ts --no-add-ons --no-install` (JavaScript uses `--no-types`) |
| Playwright | `create-playwright@1` | `create-playwright <name> --quiet --lang=TypeScript --browser=chromium --no-browsers` (JavaScript uses `--lang=js`) |

The caller must pass `confirmed_trust: true` after the user approves the
target folder. The target must be an absolute path to a missing or strictly
empty directory with an existing parent. The core rejects symlink targets.
The folder name must start with a lowercase ASCII letter or digit and may
also contain `.`, `_`, `~`, and `-` after the first character, up to 214
bytes. Angular requires a leading letter and disallows `_` and `~`.

The generator runs from the target's parent. If the nearest directory
containing a `package.json` file or a `node_modules` directory is untrusted,
the core returns `ParentUntrusted` before running npm. An `.npmrc` alone
does not establish a local prefix. npm can still read the user's `.npmrc`
as user configuration. The generator pins npm's prefix to the validated
directory or to the empty target when there is no enclosing npm project.
This keeps implicit workspace discovery and a project `.npmrc` in the
working directory from changing the approved configuration. The core removes
inherited `npm_config_prefix` and `npm_config_local_prefix` settings. Both npm
lookup and the child's `PATH` use only the request's absolute path entries.

The caller supplies `network` explicitly. With `false`, the child uses
`npm_config_offline=true` and can use packages already in the npm cache.
A cache miss surfaces as npm's error output and a `Failed` event for
the active phase. Offline mode restricts npm's own network requests.
Lifecycle scripts still run and can open network connections. With
`true`, the core removes any inherited
`npm_config_offline` so npm can use the network.

Events begin with `Phase(Generate)`, and both phases stream stdout and
stderr as `Output`. Once generation succeeds, the core saves the user's
trust approval. A failed trust write ends the run before install. For
React, Vite, Vue, Angular, and SvelteKit, the core then emits
`Phase(Install)`, reloads the trust store, and runs
`npm install --prefix=<target> --no-audit --no-fund` in the target if it is
still trusted.
Playwright installs its npm dependencies during generation.

`Finished` delivers the result of the flow. Calling
`ScaffoldKiller::kill()` or dropping the handle cancels the active process
group and prevents a pending install. Failed or cancelled runs leave the
files generated so far in place. Trust is saved only after successful
generation and stays in place if a later install fails or is cancelled.

The summary carries the project directory, template, detected package
manager, and sorted project-relative paths. The walk skips `.git` and
`node_modules`, treats symlinks as leaves, and visits at most 10,000 entries.
The dev run descriptor is a `tempest_run::RunConfiguration` named after the
root package's declared `dev` script, or `start` for Angular, with a
`Target::Script` for that package directory and script.
The descriptor is absent if the script is missing
or the template is Playwright. SvelteKit includes a Node debug launch
descriptor when `node_modules/vite/bin/vite.js` exists, with argument
`dev` and the project directory as the working directory. Playwright's
next step is `npx playwright install` to download browsers when desired.
The descriptors are returned as data.

The default tests use a fake npm and run offline. The opt-in test exercises
all six generators with `cargo test -p tempest-scaffold -- --ignored`.
It downloads packages into its own temporary npm cache, checks for at
least 12 GiB free before each template, and deletes its temporary targets
and cache. The dependencies and cache can use 1–2 GiB, and npm needs
network access.

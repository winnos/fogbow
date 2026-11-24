# Project scaffold

`tempest-scaffold` is the Unix backend for generating a new project from an
official template. Call `catalogue()` to populate the template picker and
`start()` to run the selection.

The generator command is `npm exec --yes --package=<package> -- <arguments>`.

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
containing `package.json`, `node_modules`, or `.npmrc` is untrusted, the
core returns `ParentUntrusted` before running npm. Both npm lookup and the
child's `PATH` use only the request's absolute path entries.

The caller supplies `network` explicitly. With `false`, the child uses
`npm_config_offline=true` and can use packages already in the npm cache.
A cache miss surfaces as npm's error output and a `Failed` event for
the active phase. With `true`, the core removes any inherited
`npm_config_offline` so npm can use the network.

Events begin with `Phase(Generate)`, followed by stdout and stderr chunks
as `Output`, then `Finished`. Calling `ScaffoldKiller::kill()` or dropping
the handle cancels the process group. Failed or cancelled runs leave
generated files in place. On success, the summary carries the project
directory, template, and sorted project-relative paths. The walk skips
`.git` and `node_modules`, treats symlinks as leaves, and visits at most
10,000 entries.

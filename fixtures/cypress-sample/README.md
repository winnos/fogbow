# Cypress fixture

Run `./prepare.sh` to install the pinned packages from the lockfile using a
temporary npm cache. Preparation skips the Cypress binary download.

| Package | Version | Licence |
| --- | --- | --- |
| Cypress | 14.5.4 | MIT |
| Vite | 6.3.5 | MIT |
| React | 18.3.1 | MIT |
| React DOM | 18.3.1 | MIT |
| @vitejs/plugin-react | 4.4.1 | MIT |

From this directory, install the matching Cypress binary into the user cache
outside the repository, then verify it using the same local CLI.

```sh
env -u CYPRESS_INSTALL_BINARY -u CYPRESS_CACHE_FOLDER node_modules/.bin/cypress install
node_modules/.bin/cypress verify
```

`node_modules/.bin/cypress run --e2e` serves the local `index.html` and runs
one passing test and one deliberate failure. `node_modules/.bin/cypress run
--component` mounts a React button through the Vite dev server and passes.
Both runs use the bundled headless Electron browser and local content.

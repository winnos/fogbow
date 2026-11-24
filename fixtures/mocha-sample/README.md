# Mocha fixture

Run `./prepare.sh` to install Mocha 12.0.3 (MIT) and c8 12.0.0 (ISC)
from the committed lockfile using a temporary npm cache.

The main package uses the BDD interface and the dependency-free `tdd/`
sub-package uses the TDD interface with the parent's installed Mocha.
Both packages contain a deliberately failing test. Their `spec` globs
exercise the way Mocha combines configured and selected files.

The lockfile also includes `argparse` (PSF-2.0), plus `glob`, `lru-cache`,
`minimatch`, `minipass` and `path-scurry` (BlueOak-1.0.0). These packages
are fixture-only and are never linked or distributed with Tempest.

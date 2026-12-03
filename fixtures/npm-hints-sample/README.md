# npm version hint fixture

This package exercises offline dependency hints. Open the directory with
`npm_config_cache` pointing here to read the committed `_cacache`. Run
`python3 build-cache.py` to regenerate its index and content from `packuments/`.
The versions and advisory records are fixture data. No install or registry
request is needed.

//! A repeatable search scene fixture with no language server or repository.
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub fn build(directory: &Path) -> io::Result<PathBuf> {
    let root = directory.join("search-scene");
    fs::create_dir_all(root.join("src"))?;
    for (name, text) in [
        (
            "src/cache.ts",
            "export const sessionCache = new Map<string, Session>();\nexport function clearSessions() { sessionCache.clear(); }\n",
        ),
        (
            "src/router.ts",
            "import { sessionCache } from './cache';\nexport const readSession = (id: string) => sessionCache.get(id);\n",
        ),
        (
            "src/session.ts",
            "export interface Session { id: string; }\nexport const sessionKey = 'current-session';\n",
        ),
    ] {
        fs::write(root.join(name), text)?;
    }
    Ok(root)
}

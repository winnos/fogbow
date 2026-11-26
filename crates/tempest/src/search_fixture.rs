//! A repeatable search scene fixture with no language server or repository.
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use tempest_ui::state::scenes::SearchScene;

pub fn build(directory: &Path, kind: SearchScene) -> io::Result<PathBuf> {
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
    if kind == SearchScene::Preview {
        use std::fmt::Write as _;
        let mut text = "export function sessionUrl() {\n".to_owned();
        for line in 1..=24 {
            match line {
                12 => text.push_str("    const sessionKey = readCookie('sid');\n"),
                13 => text.push_str("    const url = buildUrl(sessionKey);\n"),
                _ => writeln!(text, "    // Session routing step {line}").unwrap(),
            }
        }
        text.push_str("    return url;\n}\n");
        fs::write(root.join("src/preview.ts"), text)?;
    }
    if matches!(kind, SearchScene::UsagesResults | SearchScene::UsagesEmpty) {
        for (name, text) in [
            ("router.ts", "import { sessionCount } from './session';\n"),
            (
                "session.ts",
                "export let sessionCount = 0;\nfunction unusedHelper() {}\n",
            ),
            (
                "reader.ts",
                "export function count() { return sessionCount; }\n",
            ),
            (
                "writer.ts",
                "// Keep a count of active sessions.\nexport function updateCount() {\n    sessionCount += 1;\n}\n",
            ),
        ] {
            fs::write(root.join("src").join(name), text)?;
        }
    }
    if matches!(
        kind,
        SearchScene::UsagesPopup | SearchScene::UsagesPopupAnalysing
    ) {
        for (name, text) in [
            (
                "router.ts",
                "import { sessionCount } from './session';\nvoid sessionCount;\nvoid sessionCount;\n",
            ),
            (
                "reader.ts",
                "export const count = () => sessionCount;\nvoid sessionCount;\nvoid sessionCount;\n",
            ),
            ("writer.ts", "sessionCount += 1;\nsessionCount -= 1;\n"),
        ] {
            fs::write(root.join("src").join(name), text)?;
        }
    }
    if kind.is_everywhere() {
        fs::write(
            root.join("src/search.ts"),
            "export class SearchIndex {}\nexport interface SearchQuery {}\nexport enum SearchScope { Project }\nexport class SearchResults {}\nexport class SearchSession {}\nexport class SearchHistory {}\nexport function searchFiles() {}\n// Search results preserve source order.\n// tiếng\n",
        )?;
    }
    Ok(root)
}

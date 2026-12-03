use tempest_bookmarks::{Bookmark, Mnemonic, Target};

pub(crate) const KEYS: &[u8; 36] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";
pub(crate) const COLUMNS: usize = 6;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Grid {
    pub used: [Option<String>; KEYS.len()],
    pub selected: usize,
}

impl Grid {
    pub fn new(bookmarks: &[Bookmark], current: Option<Mnemonic>) -> Self {
        let mut used = std::array::from_fn(|_| None);
        for bookmark in bookmarks {
            if let Some(mnemonic) = bookmark.mnemonic {
                used[index(mnemonic)] = Some(location(bookmark));
            }
        }
        Self {
            used,
            selected: current.map_or(0, index),
        }
    }

    pub fn move_selection(&mut self, key: &str) -> bool {
        let distance = match key {
            "left" => KEYS.len() - 1,
            "right" => 1,
            "up" => KEYS.len() - COLUMNS,
            "down" => COLUMNS,
            _ => return false,
        };
        self.selected = (self.selected + distance) % KEYS.len();
        true
    }
}

fn index(mnemonic: Mnemonic) -> usize {
    KEYS.iter()
        .position(|&key| char::from(key) == mnemonic.get())
        .unwrap()
}

pub(crate) fn mnemonic(key: &str) -> Option<Mnemonic> {
    let [byte] = *key.as_bytes() else { return None };
    Mnemonic::new(char::from(byte))
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Choice {
    Add,
    Remove,
    Reassign,
}

pub(crate) fn choice(existing: Option<&Bookmark>, picked: Option<Mnemonic>) -> Choice {
    match existing {
        Some(bookmark) if picked.is_none() || bookmark.mnemonic == picked => Choice::Remove,
        Some(_) => Choice::Reassign,
        None => Choice::Add,
    }
}

pub(crate) fn location(bookmark: &Bookmark) -> String {
    match bookmark.target {
        Target::File => bookmark.path.display().to_string(),
        Target::Line(row) => format!("{}:{}", bookmark.path.display(), row + 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempest_bookmarks::{BookmarkStore, NewBookmark};

    #[test]
    fn bookmark_grid_keys_and_selection() {
        for &key in KEYS {
            let key = char::from(key);
            assert_eq!(
                mnemonic(&key.to_ascii_lowercase().to_string())
                    .unwrap()
                    .get(),
                key
            );
        }
        for key in ["", "enter", "é", "-", "aa"] {
            assert_eq!(mnemonic(key), None);
        }
        let mut grid = Grid::new(&[], mnemonic("A"));
        assert_eq!(KEYS[grid.selected], b'A');
        assert!(grid.move_selection("down"));
        assert_eq!(KEYS[grid.selected], b'G');
        assert!(grid.move_selection("left"));
        assert_eq!(KEYS[grid.selected], b'F');
    }

    #[test]
    fn bookmark_grid_marks_used_cells_and_same_key_removes() {
        let root = tempfile::tempdir().unwrap();
        let support = tempfile::tempdir().unwrap();
        let mut store = BookmarkStore::open(support.path(), root.path()).unwrap();
        let a = mnemonic("A").unwrap();
        store
            .add(NewBookmark {
                path: std::path::Path::new("src/notes.txt"),
                target: Target::Line(1),
                text: Some("first\nsecond\n"),
                mnemonic: Some(a),
                description: "",
                replace: false,
            })
            .unwrap();
        let bookmark = store.by_mnemonic(a).unwrap();
        let grid = Grid::new(store.bookmarks(), Some(a));
        assert_eq!(grid.used[grid.selected].as_deref(), Some("src/notes.txt:2"));
        assert_eq!(grid.used.iter().flatten().count(), 1);
        assert_eq!(choice(Some(bookmark), Some(a)), Choice::Remove);
        assert_eq!(choice(Some(bookmark), mnemonic("3")), Choice::Reassign);
        assert_eq!(choice(None, Some(a)), Choice::Add);
    }
}

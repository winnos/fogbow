use super::{documents::Document, settings::Settings};
use tempest_text::LineEnding;

pub struct FileStatus {
    pub line_ending: &'static str,
    pub encoding: &'static str,
    pub indentation: String,
    pub read_only: Option<String>,
}

pub fn file_status(doc: &Document, settings: &Settings) -> Option<FileStatus> {
    let buffer = doc.buffer.as_ref()?;
    let line_ending = match buffer.line_ending() {
        LineEnding::Lf => "LF",
        LineEnding::Crlf => "CRLF",
    };
    let encoding = if !doc.valid_utf8 {
        "Not UTF-8"
    } else if buffer.line(0).is_some_and(|line| {
        line.chunks()
            .next()
            .is_some_and(|text| text.starts_with('\u{feff}'))
    }) {
        "UTF-8 with BOM"
    } else {
        "UTF-8"
    };
    let indent = doc.indentation(settings);
    let indentation = match (indent.insert_spaces, indent.size) {
        (true, 1) => "1 space".into(),
        (true, size) => format!("{size} spaces"),
        (false, _) => format!("Tab ({})", indent.tab_width),
    };
    Some(FileStatus {
        line_ending,
        encoding,
        indentation,
        read_only: doc.read_only_reason.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::documents::Documents;

    fn open(path: &std::path::Path, bytes: &[u8]) -> Documents {
        std::fs::write(path, bytes).unwrap();
        let mut documents = Documents::default();
        let request = documents.request_open(path.to_owned(), None).unwrap();
        documents.complete_open(
            request.id,
            Ok(tempest_project::open_file(&request.path).unwrap()),
        );
        documents
    }

    #[test]
    fn line_ending_follows_the_first_newline() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("file.ts");
        for (text, ending) in [
            ("a\nb\r\nc", "LF"),
            ("a\r\nb\nc", "CRLF"),
            ("no newline", "LF"),
        ] {
            let docs = open(&path, text.as_bytes());
            let status = file_status(docs.active().unwrap(), &Settings::default()).unwrap();
            assert_eq!(status.line_ending, ending);
        }
    }

    #[test]
    fn encoding_names_utf8_bom_and_invalid_only() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("file.ts");
        for (bytes, expected) in [
            ("tiếng Việt".as_bytes(), "UTF-8"),
            ("\u{feff}text".as_bytes(), "UTF-8 with BOM"),
            (b"\xef\xbb\xbf\xff".as_slice(), "Not UTF-8"),
        ] {
            let docs = open(&path, bytes);
            let status = file_status(docs.active().unwrap(), &Settings::default()).unwrap();
            assert_eq!(status.encoding, expected);
        }
    }

    #[test]
    fn indentation_prefers_editorconfig_over_settings() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("file.ts");
        let mut docs = open(&path, b"");
        let settings = Settings {
            tab_size: 4,
            insert_spaces: true,
            ..Settings::default()
        };
        let status = |docs: &Documents, settings: &Settings| {
            file_status(docs.active().unwrap(), settings)
                .unwrap()
                .indentation
        };
        assert_eq!(status(&docs, &settings), "4 spaces");
        assert_eq!(
            status(
                &docs,
                &Settings {
                    tab_size: 1,
                    ..settings.clone()
                }
            ),
            "1 space"
        );
        let tabs = Settings {
            insert_spaces: false,
            ..settings
        };
        assert_eq!(status(&docs, &tabs), "Tab (4)");

        std::fs::write(
            temp.path().join(".editorconfig"),
            "root = true\n[*]\nindent_style = space\nindent_size = 2\n",
        )
        .unwrap();
        let key = docs.active().unwrap().key().unwrap().clone();
        docs.configure_open(
            &key,
            tempest_project::editorconfig::resolve(&path, temp.path()),
        );
        assert_eq!(status(&docs, &tabs), "2 spaces");
    }

    #[test]
    fn a_document_without_a_buffer_has_no_file_status() {
        let mut docs = Documents::default();
        docs.request_open("loading.ts".into(), None).unwrap();
        assert!(file_status(docs.active().unwrap(), &Settings::default()).is_none());
    }
}

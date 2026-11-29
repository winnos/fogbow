use super::{
    hover::WordKey,
    markdown::{Block, Document},
    requests::Slot,
};

pub enum Content {
    Type(Block),
    Empty,
}

pub struct Card {
    pub key: WordKey,
    pub anchor: usize,
    pub content: Content,
}

#[derive(Default)]
pub struct TypeInfo {
    pub slot: Slot,
    pub card: Option<Card>,
}

pub fn first_code_block(document: &Document) -> Option<Block> {
    fn find(blocks: &[Block]) -> Option<&Block> {
        blocks.iter().find_map(|block| match block {
            Block::Code { .. } => Some(block),
            Block::List { items, .. } => items.iter().find_map(|item| find(item)),
            Block::Quote(children) => find(children),
            _ => None,
        })
    }

    find(&document.blocks).cloned()
}

/// An alias hover ends with the `import …` line that brought the name in; the
/// type card keeps only the declaration above it.
pub fn without_alias_import(block: Block) -> Block {
    let Block::Code {
        language,
        text,
        spans,
    } = block
    else {
        return block;
    };
    let body = text.trim_end_matches('\n');
    let end = match body.rfind('\n') {
        Some(end) if text.starts_with("(alias)") && body[end + 1..].starts_with("import ") => end,
        _ => {
            return Block::Code {
                language,
                text,
                spans,
            };
        }
    };
    Block::Code {
        language,
        text: text[..end].to_owned(),
        spans: spans
            .into_iter()
            .filter(|(range, _)| range.start < end)
            .map(|(range, token)| (range.start..range.end.min(end), token))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::{TypeInfo, first_code_block, without_alias_import};
    use crate::state::markdown::{Block, Document, Inline};
    use tempest_syntax::Token;

    fn prose() -> Block {
        Block::Paragraph(vec![Inline::Text("Some documentation".into())])
    }

    fn code() -> Block {
        Block::Code {
            language: Some("typescript".into()),
            text: "const value: string".into(),
            spans: vec![(0..5, Token::Keyword)],
        }
    }

    fn document(blocks: Vec<Block>) -> Document {
        Document {
            blocks,
            ..Document::default()
        }
    }

    #[test]
    fn first_code_block_skips_prose_and_preserves_highlighting() {
        let later = Block::Code {
            language: None,
            text: "A later example".into(),
            spans: Vec::new(),
        };
        let hover = document(vec![prose(), code(), later]);
        assert_eq!(first_code_block(&hover), Some(code()));
    }

    #[test]
    fn hover_without_a_code_block_has_no_type() {
        let hover = document(vec![
            prose(),
            Block::Paragraph(vec![Inline::Code("string".into())]),
        ]);
        assert_eq!(first_code_block(&hover), None);
    }

    #[test]
    fn first_code_block_can_be_inside_a_list_and_quote() {
        let later = Block::Code {
            language: None,
            text: "A later example".into(),
            spans: Vec::new(),
        };
        let hover = document(vec![
            Block::List {
                ordered: false,
                items: vec![vec![prose()], vec![Block::Quote(vec![code()])]],
            },
            later,
        ]);
        assert_eq!(first_code_block(&hover), Some(code()));
    }

    #[test]
    fn type_info_starts_without_a_card() {
        assert!(TypeInfo::default().card.is_none());
    }

    #[test]
    fn an_alias_keeps_only_its_declaration() {
        let declaration = "(alias) formatSize(size: number): string";
        let alias = Block::Code {
            language: Some("typescript".into()),
            text: format!("{declaration}\nimport formatSize\n"),
            spans: vec![(8..18, Token::Function), (41..47, Token::Keyword)],
        };
        assert_eq!(
            without_alias_import(alias),
            Block::Code {
                language: Some("typescript".into()),
                text: declaration.into(),
                spans: vec![(8..18, Token::Function)],
            }
        );
    }

    #[test]
    fn a_multi_line_alias_keeps_its_whole_declaration() {
        let declaration = "(alias) type Manifest = {\n    label: string;\n}";
        let alias = Block::Code {
            language: None,
            text: format!("{declaration}\nimport Manifest"),
            spans: Vec::new(),
        };
        assert_eq!(
            without_alias_import(alias),
            Block::Code {
                language: None,
                text: declaration.into(),
                spans: Vec::new(),
            }
        );
    }

    #[test]
    fn a_type_that_is_not_an_alias_is_unchanged() {
        let imported = Block::Code {
            language: None,
            text: "const value: string\nimport value".into(),
            spans: Vec::new(),
        };
        assert_eq!(without_alias_import(imported.clone()), imported);
        assert_eq!(without_alias_import(code()), code());
        assert_eq!(without_alias_import(prose()), prose());
    }
}

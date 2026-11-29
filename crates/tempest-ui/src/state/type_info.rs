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

#[cfg(test)]
mod tests {
    use super::{TypeInfo, first_code_block};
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
}

use std::{ops::Range, sync::Arc};

use tempest_syntax::{
    Span, SyntaxState,
    sfc::{Block, Blocks, Flavour, split},
};
use tempest_text::{AppliedTransaction, Buffer};

pub(super) fn highlight(
    cache: &mut Option<Blocks>,
    html: &SyntaxState,
    buffer: &Buffer,
    flavour: Flavour,
    edits: &[AppliedTransaction],
    ranges: &[Range<usize>],
    spans: Vec<Span>,
) -> (Vec<Span>, Arc<[Block]>) {
    let blocks = match cache {
        Some(blocks) => {
            blocks.reparse(html.tree(), buffer, flavour, edits);
            blocks
        }
        None => cache.insert(split(html.tree(), buffer, flavour)),
    };
    (blocks.highlights(buffer, ranges, spans), blocks.map())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        lsp::server_language,
        state::{documents::Documents, syntax::DocumentSyntax},
    };
    use tempest_syntax::{language_for_path, sfc::Kind};
    use tempest_text::{Change, SelectionSet, Transaction};

    const VUE: &str = "<template><p>Hey</p></template>\n<script setup lang='ts'>const n: number = 1;</script>\n<style>p { color: red; }</style>";

    fn change(buffer: &mut Buffer, range: Range<usize>, text: &str) -> AppliedTransaction {
        let mut selections = SelectionSet::caret(0);
        Transaction::new(
            vec![Change::new(range, text)],
            selections.clone(),
            selections.clone(),
        )
        .apply(buffer, &mut selections)
        .unwrap()
    }

    fn block(cache: &Blocks, kind: Kind) -> Block {
        cache
            .map()
            .iter()
            .find(|block| block.kind == kind)
            .unwrap()
            .clone()
    }

    fn check_reparse(
        range: Range<usize>,
        text: &str,
        additional_full_parses: usize,
    ) -> (Blocks, Vec<Span>) {
        let language = language_for_path("test.vue").unwrap();
        let mut buffer = Buffer::new(VUE);
        let mut html = SyntaxState::new(language, &buffer).unwrap();
        let mut parsed = split(html.tree(), &buffer, Flavour::Vue);
        let initial_full_parses = parsed.full_parses();
        assert_eq!(initial_full_parses, 3);
        let edit = change(&mut buffer, range, text);
        html.apply(&edit);
        html.reparse(&buffer);
        parsed.reparse(html.tree(), &buffer, Flavour::Vue, &[edit]);
        assert_eq!(
            parsed.full_parses(),
            initial_full_parses + additional_full_parses
        );
        let mut fresh = split(html.tree(), &buffer, Flavour::Vue);
        let spans = parsed.highlights(&buffer, &[0..buffer.len_bytes()], Vec::new());
        assert_eq!(
            spans,
            fresh.highlights(&buffer, &[0..buffer.len_bytes()], Vec::new())
        );
        (parsed, spans)
    }

    #[test]
    fn an_edit_in_the_style_block_keeps_the_script_sub_tree() {
        let color = VUE.find("red").unwrap();
        let (blocks, _) = check_reparse(color..color + 3, "navy", 0);
        assert_eq!(
            block(&blocks, Kind::Script).content.start,
            VUE.find("const n").unwrap()
        );
    }

    #[test]
    fn changing_lang_reparses_that_block_only() {
        let lang = VUE.find("'ts'").unwrap() + 1;
        let (blocks, _) = check_reparse(lang..lang + 2, "tsx", 1);
        assert_eq!(block(&blocks, Kind::Script).language, Some("tsx"));
    }

    #[test]
    fn an_edit_in_the_template_shifts_the_style_sub_tree_without_a_full_parse() {
        let at = VUE.find("Hey").unwrap();
        let value = "Tiếng Việt\n";
        let (blocks, _) = check_reparse(at..at, value, 0);
        assert_eq!(
            block(&blocks, Kind::Style).content.start,
            VUE.find("p { color:").unwrap() + value.len()
        );
    }

    #[test]
    fn spans_stay_sorted_after_a_block_edit() {
        let at = VUE.find("color").unwrap();
        let (_, spans) = check_reparse(at..at, "/* màu */ ", 0);
        assert!(
            spans
                .windows(2)
                .all(|pair| pair[0].range.end <= pair[1].range.start)
        );
    }

    #[test]
    fn server_language_is_none_for_vue_and_svelte() {
        let mut docs = Documents::default();
        for path in ["file.vue", "file.svelte"] {
            let request = docs.request_open(path.into(), None).unwrap();
            assert_eq!(
                server_language(docs.get(request.id).unwrap()),
                None,
                "{path}"
            );
        }
    }

    #[test]
    fn publishes_the_block_map_only_for_its_version() {
        let language = language_for_path("test.vue").unwrap();
        let mut syntax = DocumentSyntax::default();
        let mut buffer = Buffer::new(VUE);
        let job = syntax
            .request(language, buffer.clone(), 1, vec![0..buffer.len_bytes()])
            .unwrap();
        assert!(syntax.finish(job.run(), 1));
        assert_eq!(syntax.blocks(1).unwrap().len(), 3);
        let change = change(&mut buffer, 0..0, "\n");
        syntax.edited(&[change]);
        assert!(syntax.blocks(2).is_none());
        let job = syntax
            .request(language, buffer.clone(), 2, vec![0..buffer.len_bytes()])
            .unwrap();
        assert!(syntax.finish(job.run(), 2));
        assert_eq!(syntax.blocks(2).unwrap()[0].tag.start, 1);
        assert!(syntax.blocks(1).is_none());
    }
}

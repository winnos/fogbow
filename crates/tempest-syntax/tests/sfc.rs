use std::ops::Range;
use tempest_syntax::{Highlighter, Span, language_for_path};
use tempest_text::Buffer;
use tree_sitter::{InputEdit, Parser, Point, Range as IncludedRange};

fn point(buffer: &Buffer, byte: usize) -> Point {
    let position = buffer.byte_to_utf8_position(byte);
    Point::new(position.row, position.column)
}

fn include(parser: &mut Parser, buffer: &Buffer, bytes: Range<usize>) {
    parser
        .set_included_ranges(&[IncludedRange {
            start_byte: bytes.start,
            end_byte: bytes.end,
            start_point: point(buffer, bytes.start),
            end_point: point(buffer, bytes.end),
        }])
        .unwrap();
}

fn shift(spans: &[Span], start: usize) -> Vec<Span> {
    spans
        .iter()
        .map(|span| Span {
            range: span.range.start + start..span.range.end + start,
            token: span.token,
        })
        .collect()
}

#[test]
fn p0_included_ranges_use_document_coordinates_and_shift_incrementally() {
    let before = "<template>tiếng Việt</template>\n<script>\n";
    let after = "\n</script>\n<style></style>\n";
    let inserted = "<!-- shifted -->\n";
    for (file, source) in [
        ("block.ts", "const count: number = 1;"),
        ("block.tsx", "const view = <p>{1}</p>;"),
        ("block.js", "const count = 1;"),
        ("block.css", ".row { color: #369; }"),
        ("block.scss", "$tone: #369; .row { color: $tone; }"),
        ("block.less", "@tone: #369; .row { color: @tone; }"),
    ] {
        let language = language_for_path(file).unwrap();
        let mut parser = Parser::new();
        parser.set_language(&language.grammar).unwrap();
        let mut highlighter = Highlighter::new(language).unwrap();
        let slice = Buffer::new(source);
        let single = parser.parse(source, None).unwrap();
        assert!(!single.root_node().has_error(), "{file}");
        let standalone = highlighter.spans(&single, &slice, 0..source.len());
        assert!(!standalone.is_empty(), "{file}");

        let document = format!("{before}{source}{after}");
        let buffer = Buffer::new(&document);
        let content = before.len()..before.len() + source.len();
        include(&mut parser, &buffer, content.clone());
        let mut tree = parser.parse(&document, None).unwrap();
        assert_eq!(tree.root_node().byte_range(), content, "{file}");
        assert_eq!(
            tree.root_node().start_position(),
            point(&buffer, content.start),
            "{file}"
        );
        assert_eq!(
            highlighter.spans(&tree, &buffer, content.clone()),
            shift(&standalone, content.start),
            "{file}"
        );

        let shifted = format!("{inserted}{document}");
        let shifted_buffer = Buffer::new(&shifted);
        tree.edit(&InputEdit {
            start_byte: 0,
            old_end_byte: 0,
            new_end_byte: inserted.len(),
            start_position: Point::new(0, 0),
            old_end_position: Point::new(0, 0),
            new_end_position: point(&shifted_buffer, inserted.len()),
        });
        let content = content.start + inserted.len()..content.end + inserted.len();
        include(&mut parser, &shifted_buffer, content.clone());
        let incremental = parser.parse(&shifted, Some(&tree)).unwrap();
        let fresh = parser.parse(&shifted, None).unwrap();
        let spans = highlighter.spans(&incremental, &shifted_buffer, content.clone());
        assert_eq!(incremental.root_node().byte_range(), content, "{file}");
        assert_eq!(
            incremental.root_node().start_position(),
            fresh.root_node().start_position(),
            "{file}"
        );
        assert_eq!(
            spans,
            highlighter.spans(&fresh, &shifted_buffer, content.clone()),
            "{file}"
        );
        assert_eq!(spans, shift(&standalone, content.start), "{file}");
    }
    eprintln!(
        "P0 passed on tree-sitter 0.27.2. TypeScript, TSX, JavaScript, CSS, SCSS and Less included ranges produce document-coordinate nodes and spans. Incremental reparses after a preceding newline insertion match fresh parses."
    );
}

use tempest_syntax::{
    SyntaxState, Token,
    sfc::{Block, Blocks, Flavour, Kind, split},
};

fn fixture(source: &str, flavour: Flavour) -> (Buffer, Blocks) {
    let buffer = Buffer::new(source);
    let html = SyntaxState::new(language_for_path("fixture.html").unwrap(), &buffer).unwrap();
    let blocks = split(html.tree(), &buffer, flavour);
    (buffer, blocks)
}

fn text(buffer: &Buffer, range: Range<usize>) -> String {
    buffer.slice(range).unwrap().to_string()
}

fn highlighted(source: &str, flavour: Flavour) -> Vec<Span> {
    let (buffer, mut blocks) = fixture(source, flavour);
    blocks.highlights(&buffer, &[0..buffer.len_bytes()], Vec::new())
}

#[test]
fn splits_template_script_setup_and_scoped_style() {
    let source = include_str!("../../../fixtures/vue-sample/src/App.vue");
    let (buffer, blocks) = fixture(source, Flavour::Vue);
    let blocks = blocks.map();
    let [template, script, style] = blocks.as_ref() else {
        panic!("{blocks:?}");
    };
    assert_eq!(template.kind, Kind::Template);
    assert_eq!(text(&buffer, template.tag.clone()), "<template>");
    assert!(text(&buffer, template.content.clone()).contains("HelloCard"));
    assert_eq!(script.kind, Kind::Script);
    assert!(script.attributes.setup);
    assert_eq!(script.language, Some("ts"));
    assert!(text(&buffer, script.content.clone()).contains("const count"));
    assert_eq!(style.kind, Kind::Style);
    assert!(style.attributes.scoped);
    assert_eq!(style.language, Some("scss"));
}

#[test]
fn reads_lang_attributes_for_every_supported_language() {
    for (tag, attrs, extension) in [
        ("script", "", "js"),
        ("script", " lang='js'", "js"),
        ("script", " lang=jsx", "jsx"),
        ("script", " lang=\"ts\"", "ts"),
        ("script", " lang='tsx'", "tsx"),
        ("style", "", "css"),
        ("style", " lang=css", "css"),
        ("style", " lang='scss'", "scss"),
        ("style", " lang=\"less\"", "less"),
        ("style", " lang='postcss'", "css"),
    ] {
        let source = format!("<{tag}{attrs}>\n</{tag}>");
        assert_eq!(
            fixture(&source, Flavour::Vue).1.map()[0].language,
            Some(extension),
            "{source}"
        );
    }
    let (_, blocks) = fixture(
        "<script type='text/typescript'>let n: number</script>",
        Flavour::Svelte,
    );
    assert_eq!(blocks.map()[0].language, Some("ts"));
}

#[test]
fn a_src_block_is_empty() {
    let (_, blocks) = fixture("<script src='./external.js'></script>", Flavour::Vue);
    let blocks = blocks.map();
    assert_eq!(blocks[0].attributes.src.as_deref(), Some("./external.js"));
    assert!(blocks[0].content.is_empty());
    assert_eq!(blocks[0].language, None);
}

#[test]
fn unknown_block_languages_stay_plain() {
    let source = include_str!("../../../fixtures/vue-sample/src/Legacy.vue");
    let (_, blocks) = fixture(source, Flavour::Vue);
    let blocks = blocks.map();
    assert_eq!(
        blocks.iter().map(|block| block.kind).collect::<Vec<_>>(),
        [Kind::Template, Kind::Script, Kind::Style, Kind::Custom]
    );
    assert!(blocks.iter().all(|block| block.language.is_none()));
    let source = "<style lang='sass'>$long-variable: red</style>";
    assert!(highlighted(source, Flavour::Vue).is_empty());
}

#[test]
fn svelte_markup_is_everything_outside_script_and_style() {
    let source = "<p>before</p>\n<script>let n = 1;</script>\n<p>{n}</p>\n<style>p { color: red }</style>\n<p>after</p>";
    let (buffer, blocks) = fixture(source, Flavour::Svelte);
    let markup: String = blocks
        .map()
        .iter()
        .filter(|b| b.kind == Kind::Markup)
        .map(|block| text(&buffer, block.content.clone()))
        .collect();
    assert_eq!(markup, "<p>before</p>\n\n<p>{n}</p>\n\n<p>after</p>");
}

#[test]
fn svelte_module_script_is_a_second_script_block() {
    let source = "<script lang='ts'>let n = 1</script>\n<script module context='module'>const shared = 2</script>";
    let (_, blocks) = fixture(source, Flavour::Svelte);
    let blocks = blocks.map();
    let scripts: Vec<_> = blocks
        .iter()
        .filter(|block| block.kind == Kind::Script)
        .collect();
    assert_eq!(scripts.len(), 2);
    assert_eq!(scripts[1].attributes.module.as_deref(), Some(""));
    assert_eq!(scripts[1].attributes.context.as_deref(), Some("module"));
}

#[test]
fn an_unclosed_script_block_ends_at_eof() {
    let source = "<template><p>Hello</p></template><script lang=ts>const name = 'tiếng";
    let (_, blocks) = fixture(source, Flavour::Vue);
    assert_eq!(blocks.map()[1].content.end, source.len());
}

#[test]
fn block_spans_are_in_document_coordinates() {
    let source = "<template><p>tiếng</p></template>\n<script lang=ts>const n: number = 1</script>\n<style>p { color: red; }</style>";
    let spans = highlighted(source, Flavour::Vue);
    let offset = source.find("const n").unwrap();
    assert!(spans.contains(&Span {
        range: offset..offset + 5,
        token: Token::Keyword
    }));
    let offset = source.find("color").unwrap();
    assert!(spans.contains(&Span {
        range: offset..offset + 5,
        token: Token::Property
    }));
}

#[test]
fn mustaches_and_svelte_block_keywords_are_tagged() {
    let vue = "<template><p>{{ value }}</p></template>";
    let spans = highlighted(vue, Flavour::Vue);
    let delimiters: Vec<_> = spans
        .iter()
        .filter(|span| span.token == Token::Embedded)
        .map(|span| &vue[span.range.clone()])
        .collect();
    assert_eq!(delimiters, ["{{", "}}"]);

    let svelte =
        "{#if a < b}{#each items as item}<p>{item}</p>{/each}{:else}<p>{@html html}</p>{/if}";
    let spans = highlighted(svelte, Flavour::Svelte);
    let keywords: Vec<_> = spans
        .iter()
        .filter(|span| span.token == Token::Keyword)
        .map(|span| &svelte[span.range.clone()])
        .collect();
    assert_eq!(keywords, ["#if", "#each", "/each", ":else", "@html", "/if"]);
    assert_eq!(
        spans
            .iter()
            .filter(|span| span.token == Token::Embedded)
            .count(),
        14
    );
}

#[test]
fn a_brace_inside_a_plain_attribute_value_is_not_tagged() {
    let svelte = r#"<p title="before {name} after" data-value="{name}">{name}</p>"#;
    let spans = highlighted(svelte, Flavour::Svelte);
    let attributed = svelte.find("before {").unwrap() + "before ".len();
    let only = svelte.find("=\"{name}\"").unwrap() + 2;
    assert!(
        !spans
            .iter()
            .any(|span| span.token == Token::Embedded && span.range.contains(&attributed))
    );
    assert!(
        spans
            .iter()
            .any(|span| span.token == Token::Embedded && span.range.contains(&only))
    );
}

fn content_of(blocks: &[Block], kind: Kind) -> Range<usize> {
    blocks
        .iter()
        .find(|block| block.kind == kind)
        .unwrap()
        .content
        .clone()
}

#[test]
fn a_less_than_inside_a_svelte_expression_keeps_the_style_block() {
    let source = "{#if x<y}<div>{a<b}</div>{/if}\n<style lang='scss'>.row { color: red; }</style>";
    let (buffer, blocks) = fixture(source, Flavour::Svelte);
    assert_eq!(
        text(&buffer, content_of(&blocks.map(), Kind::Style)),
        ".row { color: red; }"
    );
}

#[test]
fn a_less_than_inside_a_vue_mustache_keeps_the_script_block() {
    let source = "<template><p>{{ a<b }}</p></template>\n<script setup lang='ts'>const n: number = 1</script>";
    let (buffer, blocks) = fixture(source, Flavour::Vue);
    assert_eq!(
        text(&buffer, content_of(&blocks.map(), Kind::Script)),
        "const n: number = 1"
    );
}

#[test]
fn an_oversize_body_keeps_its_map_but_stays_plain() {
    let source = format!("<script>const a = 1;{}</script>", " ".repeat(1024 * 1024));
    let (_, blocks) = fixture(&source, Flavour::Vue);
    assert_eq!(blocks.map()[0].language, Some("js"));
    assert!(highlighted(&source, Flavour::Vue).is_empty());
}

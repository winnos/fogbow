//! Bounded documentation model, parsed on one dedicated thread.
use markdown::{ParseOptions, mdast::Node};
use std::{
    collections::HashMap,
    ops::Range,
    sync::{OnceLock, mpsc},
};
use tempest_lsp::hover::{Markup, MarkupKind};
use tempest_syntax::Token;

pub const INPUT_LIMIT: usize = 100_000;
pub const DEPTH_LIMIT: usize = 16;
pub const PAINT_LIMIT: usize = 16_384;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Document {
    pub blocks: Vec<Block>,
    pub truncated: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Paragraph(Vec<Inline>),
    Heading(u8, Vec<Inline>),
    Code {
        language: Option<String>,
        text: String,
        spans: Vec<(Range<usize>, Token)>,
    },
    List {
        ordered: bool,
        items: Vec<Vec<Block>>,
    },
    Quote(Vec<Block>),
    Rule,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Inline {
    Text(String),
    Code(String),
    Strong(Vec<Inline>),
    Emphasis(Vec<Inline>),
    Link { text: Vec<Inline>, url: String },
    Break,
}

fn prefix(text: &str, limit: usize) -> &str {
    let mut end = text.len().min(limit);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

// A cheap early-out before the parser allocates a tree. Container markers and
// indentation bound blocks; possible inline openers bound phrasing, including
// ambiguous delimiters that could open or close emphasis. Fences and code spans
// are opaque only where no raw HTML can start before them, and fences only at
// column 0 with no untracked fence-like line before them. The exact bound is
// `nesting`, measured on the parsed tree.
fn too_deep(text: &str) -> bool {
    let mut containers_max = 0;
    let mut inline_max = 0;
    let mut open = Vec::new();
    let html = text.find('<').unwrap_or(text.len());
    let mut fences_trusted = true;
    let mut fence: Option<(u8, usize)> = None;
    let mut code_until = 0;
    let mut offset = 0;
    // A bare carriage return ends a line for the parser too.
    while offset < text.len() {
        let line_offset = offset;
        let rest = &text[offset..];
        let end = rest.find(['\n', '\r']).unwrap_or(rest.len());
        let line = &rest[..end];
        offset += end
            + if rest[end..].starts_with("\r\n") {
                2
            } else {
                1
            };
        let trimmed = line.trim_start_matches(' ');
        let indent = line.len() - trimmed.len();
        if let Some((marker, length)) = fence {
            let run = trimmed.bytes().take_while(|b| *b == marker).count();
            if indent <= 3 && run >= length && trimmed[run..].trim().is_empty() {
                fence = None;
            }
            continue;
        }
        if line_offset >= code_until && indent == 0 && fences_trusted && line_offset <= html {
            let marker = trimmed.as_bytes().first().copied().unwrap_or_default();
            let run = trimmed.bytes().take_while(|b| *b == marker).count();
            if matches!(marker, b'`' | b'~')
                && run >= 3
                && (marker != b'`' || !trimmed[run..].contains('`'))
            {
                fence = Some((marker, run));
                open.clear();
                continue;
            }
        }
        // A fence the scan does not track may be open, so a later column-0
        // marker could close it rather than open a new one.
        fences_trusted &= !line.contains("```") && !line.contains("~~~");
        if line_offset < code_until {
            // A multiline code span has no container syntax on this line.
            if line_offset + line.len() <= code_until {
                continue;
            }
        }
        if line.trim().is_empty() {
            open.clear();
        }
        let bytes = line.as_bytes();
        let mut at = code_until.saturating_sub(line_offset).min(bytes.len());
        let mut containers = 0;
        loop {
            let start = at;
            let mut spaces = 0;
            while at < bytes.len() && matches!(bytes[at], b' ' | b'\t') {
                spaces += if bytes[at] == b'\t' { 4 } else { 1 };
                at += 1;
            }
            containers += spaces / 2;
            if bytes.get(at) == Some(&b'>') {
                containers += 1;
                at += 1;
            } else {
                let marker = at;
                if bytes
                    .get(at)
                    .is_some_and(|b| matches!(b, b'-' | b'+' | b'*'))
                {
                    at += 1;
                } else {
                    while bytes.get(at).is_some_and(u8::is_ascii_digit) {
                        at += 1;
                    }
                    if at == marker || !bytes.get(at).is_some_and(|b| matches!(b, b'.' | b')')) {
                        at = marker;
                    } else {
                        at += 1;
                    }
                }
                if at > marker && bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
                    containers += 1;
                } else {
                    at = marker;
                    break;
                }
            }
            if at == start {
                break;
            }
        }
        containers_max = containers_max.max(containers);
        if containers_max + inline_max > DEPTH_LIMIT {
            return true;
        }
        while at < bytes.len() {
            if line_offset + at < code_until {
                at = (code_until - line_offset).min(bytes.len());
                continue;
            }
            let marker = bytes[at];
            if marker == b'\\' {
                at += 2;
                continue;
            }
            match marker {
                b'`' => {
                    let run = bytes[at..].iter().take_while(|b| **b == b'`').count();
                    let start = line_offset + at + run;
                    // An earlier `<` may open an autolink or raw HTML that owns this backtick.
                    let mut search = if line_offset + at < html {
                        start
                    } else {
                        text.len()
                    };
                    while let Some(next) = text[search..].find('`') {
                        let next = search + next;
                        let length = text.as_bytes()[next..]
                            .iter()
                            .take_while(|b| **b == b'`')
                            .count();
                        if length == run {
                            // Code spans cannot cross a paragraph or container
                            // boundary. Be conservative about block starters so
                            // a later backtick cannot conceal recursive blocks.
                            let same_paragraph = text[start..next].lines().skip(1).all(|line| {
                                let trimmed = line.trim_start();
                                !trimmed.is_empty()
                                    && line.len() - trimmed.len() < 4
                                    && !trimmed.starts_with(['>', '-', '+', '*', '#', '`', '~'])
                                    && !trimmed.as_bytes()[0].is_ascii_digit()
                            });
                            if same_paragraph {
                                code_until = next + length;
                            }
                            break;
                        }
                        search = next + length;
                    }
                    at += run;
                    continue;
                }
                b'[' | b'(' => open.push(marker),
                b']' | b')' => {
                    let opener = if marker == b']' { b'[' } else { b'(' };
                    if open.last() == Some(&opener) {
                        open.pop();
                    }
                }
                b'*' | b'_' | b'~' => {
                    let run = bytes[at..].iter().take_while(|b| **b == marker).count();
                    let previous = line[..at].chars().next_back();
                    let next = line[at + run..].chars().next();
                    let opening = next.is_some_and(|c| !c.is_whitespace())
                        && (marker != b'_' || previous.is_none_or(|c| !c.is_alphanumeric()));
                    if opening {
                        if run.div_ceil(2) + open.len() + containers_max > DEPTH_LIMIT {
                            return true;
                        }
                        open.extend(std::iter::repeat_n(marker, run.div_ceil(2)));
                    } else if previous.is_some_and(|c| !c.is_whitespace()) {
                        for _ in 0..run.div_ceil(2) {
                            if open.last() == Some(&marker) {
                                open.pop();
                            }
                        }
                    }
                    at += run;
                    inline_max = inline_max.max(open.len());
                    if containers_max + inline_max > DEPTH_LIMIT {
                        return true;
                    }
                    continue;
                }
                _ => (),
            }
            inline_max = inline_max.max(open.len());
            if containers_max + inline_max > DEPTH_LIMIT {
                return true;
            }
            at += 1;
        }
    }
    false
}

struct Builder {
    remaining: usize,
    truncated: bool,
}
impl Builder {
    fn text(&mut self, text: &str) -> String {
        let cut = prefix(text, self.remaining);
        let clipped = cut.len() < text.len();
        self.truncated |= clipped;
        self.remaining = if clipped {
            0
        } else {
            self.remaining - cut.len()
        };
        cut.into()
    }
    fn plain(&mut self, text: &str) -> Vec<Block> {
        let mut blocks = Vec::new();
        for line in text.lines() {
            if self.remaining == 0 {
                self.truncated = true;
                break;
            }
            blocks.push(Block::Paragraph(vec![Inline::Text(self.text(line))]));
        }
        blocks
    }
    fn inlines(&mut self, nodes: &[Node], definitions: &HashMap<String, String>) -> Vec<Inline> {
        let mut result = Vec::new();
        for node in nodes {
            if self.remaining == 0 {
                self.truncated = true;
                break;
            }
            result.push(match node {
                Node::Text(n) => Inline::Text(self.text(&n.value)),
                Node::Html(n) => Inline::Text(self.text(&n.value)),
                Node::InlineCode(n) => Inline::Code(self.text(&n.value)),
                Node::Strong(n) => Inline::Strong(self.inlines(&n.children, definitions)),
                Node::Emphasis(n) => Inline::Emphasis(self.inlines(&n.children, definitions)),
                Node::Link(n) => Inline::Link {
                    text: self.inlines(&n.children, definitions),
                    url: n.url.clone(),
                },
                Node::LinkReference(n) => Inline::Link {
                    text: self.inlines(&n.children, definitions),
                    url: definitions.get(&n.identifier).cloned().unwrap_or_default(),
                },
                Node::Image(n) => Inline::Text(self.text(&n.alt)),
                Node::ImageReference(n) => Inline::Text(self.text(&n.alt)),
                Node::Break(_) => {
                    self.remaining -= 1;
                    Inline::Break
                }
                _ => Inline::Text(self.text(&node.to_string())),
            });
        }
        result
    }
    fn blocks(
        &mut self,
        nodes: &[Node],
        source: &str,
        definitions: &HashMap<String, String>,
    ) -> Vec<Block> {
        let mut result = Vec::new();
        for node in nodes {
            if self.remaining == 0 {
                self.truncated = true;
                break;
            }
            match node {
                Node::Paragraph(n) => {
                    result.push(Block::Paragraph(self.inlines(&n.children, definitions)))
                }
                Node::Heading(n) => result.push(Block::Heading(
                    n.depth,
                    self.inlines(&n.children, definitions),
                )),
                Node::Code(n) => result.push(Block::Code {
                    language: n.lang.clone(),
                    text: self.text(&n.value),
                    spans: Vec::new(),
                }),
                Node::List(n) => {
                    let mut items = Vec::new();
                    for item in &n.children {
                        if self.remaining == 0 {
                            self.truncated = true;
                            break;
                        }
                        if let Node::ListItem(item) = item {
                            items.push(self.blocks(&item.children, source, definitions));
                        }
                    }
                    result.push(Block::List {
                        ordered: n.ordered,
                        items,
                    });
                }
                Node::Blockquote(n) => {
                    result.push(Block::Quote(self.blocks(&n.children, source, definitions)))
                }
                Node::ThematicBreak(_) => result.push(Block::Rule),
                Node::Table(_) => {
                    let text = node
                        .position()
                        .and_then(|p| source.get(p.start.offset..p.end.offset))
                        .unwrap_or_default();
                    result.push(Block::Code {
                        language: None,
                        text: self.text(text),
                        spans: Vec::new(),
                    });
                }
                Node::Definition(_) => (),
                _ => result.push(Block::Paragraph(vec![Inline::Text(
                    self.text(&node.to_string()),
                )])),
            }
        }
        result
    }
}

// The exact bound: nesting containers on the deepest path of the parsed tree,
// walked without recursion. Every node with children counts except wrappers
// that cannot contain themselves, so the tree height stays at most twice the
// result plus a constant.
fn nesting(root: &Node) -> usize {
    let mut deepest = 0;
    let mut pending = vec![(root, 0)];
    while let Some((node, depth)) = pending.pop() {
        let Some(children) = node.children() else {
            continue;
        };
        let depth = depth
            + usize::from(!matches!(
                node,
                Node::Root(_)
                    | Node::ListItem(_)
                    | Node::Paragraph(_)
                    | Node::Heading(_)
                    | Node::Table(_)
                    | Node::TableRow(_)
                    | Node::TableCell(_)
            ));
        deepest = deepest.max(depth);
        if deepest > DEPTH_LIMIT {
            break;
        }
        pending.extend(children.iter().map(|child| (child, depth)));
    }
    deepest
}

// Dropping a deep tree recursively would overflow the stack.
fn dismantle(root: Node) {
    let mut pending = vec![root];
    while let Some(mut node) = pending.pop() {
        if let Some(children) = node.children_mut() {
            pending.append(children);
        }
    }
}

// The parser converts a link or image label to text recursively before the
// tree bound can run, so every parse, bound and drop happens on this thread.
// Emphasis inside a link or image label costs about 690 bytes of stack per
// level in a debug build; the deepest label under the input cap needs 16 MiB
// there and 2.7 MiB in release. Other shapes use a constant, small stack.
const PARSE_STACK: usize = 72 << 20;

type Job = Box<dyn FnOnce() + Send>;

fn on_parse_thread<T: Send + 'static>(
    job: impl FnOnce() -> T + Send + 'static,
) -> impl Future<Output = Option<T>> + Send + 'static {
    static JOBS: OnceLock<mpsc::Sender<Job>> = OnceLock::new();
    let jobs = JOBS.get_or_init(|| {
        let (jobs, queue) = mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("markdown".into())
            .stack_size(PARSE_STACK)
            .spawn(move || {
                for job in queue {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
                }
            })
            .expect("start the markdown thread");
        jobs
    });
    let (reply, answer) = futures::channel::oneshot::channel();
    let _ = jobs.send(Box::new(move || {
        if !reply.is_canceled() {
            let _ = reply.send(job());
        }
    }));
    async move { answer.await.ok() }
}

/// Build only display data on the markdown thread; the result arrives asynchronously.
pub fn parse(markup: Vec<Markup>) -> impl Future<Output = Document> + Send + 'static {
    let parsed = on_parse_thread(move || parse_here(&markup));
    async move { parsed.await.unwrap_or_default() }
}

fn markdown_blocks(builder: &mut Builder, source: &str) -> Vec<Block> {
    match markdown::to_mdast(source, &ParseOptions::gfm()) {
        Ok(root) if nesting(&root) > DEPTH_LIMIT => {
            dismantle(root);
            builder.plain(source)
        }
        Ok(root) => {
            let mut definitions = HashMap::new();
            let mut pending = vec![&root];
            while let Some(node) = pending.pop() {
                if let Node::Definition(n) = node {
                    definitions.insert(n.identifier.clone(), n.url.clone());
                }
                if let Some(children) = node.children() {
                    pending.extend(children);
                }
            }
            match &root {
                Node::Root(root) => builder.blocks(&root.children, source, &definitions),
                _ => Vec::new(),
            }
        }
        Err(_) => builder.plain(source),
    }
}

fn parse_here(markup: &[Markup]) -> Document {
    let mut builder = Builder {
        remaining: PAINT_LIMIT,
        truncated: false,
    };
    let mut input_left = INPUT_LIMIT;
    let mut blocks = Vec::new();
    for markup in markup {
        if builder.remaining == 0 {
            builder.truncated = true;
            break;
        }
        let source = prefix(&markup.text, input_left);
        input_left -= source.len();
        builder.truncated |= source.len() < markup.text.len();
        match &markup.kind {
            MarkupKind::PlainText => blocks.extend(builder.plain(source)),
            MarkupKind::Code(language) => blocks.push(Block::Code {
                language: Some(language.clone()),
                text: builder.text(source),
                spans: Vec::new(),
            }),
            MarkupKind::Markdown if too_deep(source) => blocks.extend(builder.plain(source)),
            MarkupKind::Markdown => blocks.extend(markdown_blocks(&mut builder, source)),
        }
        if source.len() < markup.text.len() {
            break;
        }
    }
    Document {
        blocks,
        truncated: builder.truncated,
    }
}

/// Run beside parsing on the background executor, never on a render path.
pub fn color_code_blocks(document: &mut Document) {
    fn blocks(children: &mut [Block]) {
        for block in children {
            match block {
                Block::Code {
                    language: Some(language),
                    text,
                    spans,
                } if text.len() <= 20_000 => {
                    let path = match language.as_str() {
                        "ts" | "typescript" => "code.ts",
                        "tsx" => "code.tsx",
                        "js" | "javascript" => "code.js",
                        "jsx" => "code.jsx",
                        "json" => "code.json",
                        _ => continue,
                    };
                    let config = tempest_syntax::language_for_path(path)
                        .expect("supported documentation language");
                    let buffer = tempest_text::Buffer::new(text.as_str());
                    if let (Ok(syntax), Ok(mut highlighter)) = (
                        tempest_syntax::SyntaxState::new(config, &buffer),
                        tempest_syntax::Highlighter::new(config),
                    ) {
                        *spans = highlighter
                            .spans(syntax.tree(), &buffer, 0..buffer.len_bytes())
                            .into_iter()
                            .map(|span| (span.range, span.token))
                            .collect();
                    }
                }
                Block::List { items, .. } => {
                    for item in items {
                        blocks(item);
                    }
                }
                Block::Quote(children) => blocks(children),
                _ => (),
            }
        }
    }
    blocks(&mut document.blocks);
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse(markup: &[Markup]) -> Document {
        futures::executor::block_on(super::parse(markup.to_vec()))
    }
    fn document(text: &str) -> Document {
        parse(&[Markup {
            kind: MarkupKind::Markdown,
            text: text.into(),
        }])
    }
    fn inline_text(inlines: &[Inline]) -> String {
        inlines
            .iter()
            .map(|inline| match inline {
                Inline::Text(text) | Inline::Code(text) => text.clone(),
                Inline::Strong(text) | Inline::Emphasis(text) | Inline::Link { text, .. } => {
                    inline_text(text)
                }
                Inline::Break => "\n".into(),
            })
            .collect()
    }
    fn text(blocks: &[Block]) -> String {
        blocks
            .iter()
            .map(|block| match block {
                Block::Paragraph(inlines) | Block::Heading(_, inlines) => inline_text(inlines),
                Block::Code { text, .. } => text.clone(),
                Block::List { items, .. } => items.iter().map(|item| text(item)).collect(),
                Block::Quote(blocks) => text(blocks),
                Block::Rule => String::new(),
            })
            .collect()
    }
    #[test]
    fn paragraphs_inline_code_strong_emphasis_and_links_are_parsed() {
        let result = document(
            "# Heading\n\nA `code` **strong** *emphasis* [link](https://example.test).\n\n---\n\nLast.",
        );
        assert_eq!(
            result.blocks,
            vec![
                Block::Heading(1, vec![Inline::Text("Heading".into())]),
                Block::Paragraph(vec![
                    Inline::Text("A ".into()),
                    Inline::Code("code".into()),
                    Inline::Text(" ".into()),
                    Inline::Strong(vec![Inline::Text("strong".into())]),
                    Inline::Text(" ".into()),
                    Inline::Emphasis(vec![Inline::Text("emphasis".into())]),
                    Inline::Text(" ".into()),
                    Inline::Link {
                        text: vec![Inline::Text("link".into())],
                        url: "https://example.test".into()
                    },
                    Inline::Text(".".into())
                ]),
                Block::Rule,
                Block::Paragraph(vec![Inline::Text("Last.".into())]),
            ]
        );
        assert!(!result.truncated);
    }
    #[test]
    fn code_fences_and_spans_do_not_count_as_documentation_nesting() {
        for fence in ["```typescript", "~~~~typescript"] {
            let closing = if fence.starts_with('`') {
                "```"
            } else {
                "~~~~"
            };
            let source = format!(
                "{fence}\n{}{}\n{closing}\n\nSome *doc*.",
                " ".repeat(36),
                "([*_~".repeat(40)
            );
            let result = document(&source);
            assert!(
                matches!(&result.blocks[0], Block::Code { .. }),
                "{:?}",
                result.blocks
            );
            assert!(
                matches!(&result.blocks[1], Block::Paragraph(v) if matches!(&v[1], Inline::Emphasis(_)))
            );
        }
        for delimiter in ["`", "``"] {
            let source = format!("Some {delimiter}{}{delimiter} *doc*.", "([*_~".repeat(40));
            assert!(
                matches!(&document(&source).blocks[0], Block::Paragraph(v) if matches!(&v[1], Inline::Code(_)))
            );
        }
        let source = format!("`code\n{}\nend` *doc*.", "([*_~".repeat(40));
        assert!(
            matches!(&document(&source).blocks[0], Block::Paragraph(v) if matches!(&v[0], Inline::Code(_)))
        );
        assert!(too_deep(&format!("`\n{}leaf", "> ".repeat(17))));
        assert!(too_deep(&format!("`code\n{}leaf\n`", "> ".repeat(10_000))));
        assert!(too_deep(&format!(
            "`code\n\n{}leaf\n`",
            "> ".repeat(10_000)
        )));
        assert!(!too_deep(
            "```ts\r\n                                    x\r\n```\r\n"
        ));
    }
    #[test]
    fn fenced_code_keeps_its_language_and_text() {
        let result = document("```typescript\nconst x = 'ế';\n```");
        assert_eq!(
            result.blocks,
            vec![Block::Code {
                language: Some("typescript".into()),
                text: "const x = 'ế';".into(),
                spans: vec![]
            }]
        );
        let code = parse(&[Markup {
            kind: MarkupKind::Code("ts".into()),
            text: "a * b".into(),
        }]);
        assert_eq!(
            code.blocks,
            vec![Block::Code {
                language: Some("ts".into()),
                text: "a * b".into(),
                spans: vec![]
            }]
        );
    }
    #[test]
    fn plain_text_markup_is_never_parsed_as_markdown() {
        let result = parse(&[Markup {
            kind: MarkupKind::PlainText,
            text: "*x*\n**y**".into(),
        }]);
        assert_eq!(
            result.blocks,
            vec![
                Block::Paragraph(vec![Inline::Text("*x*".into())]),
                Block::Paragraph(vec![Inline::Text("**y**".into())])
            ]
        );
    }
    #[test]
    fn nested_lists_and_quotes_are_parsed() {
        let result = document("> outer\n>\n> - first\n>   - nested\n>\n> 1. ordered");
        let Block::Quote(blocks) = &result.blocks[0] else {
            panic!("{:?}", result.blocks)
        };
        assert_eq!(text(blocks), "outerfirstnestedordered");
        let Block::List {
            ordered: false,
            items,
        } = &blocks[1]
        else {
            panic!()
        };
        assert!(matches!(items[0][1], Block::List { ordered: false, .. }));
        assert!(matches!(blocks[2], Block::List { ordered: true, .. }));
    }
    #[test]
    fn raw_html_is_literal_text_and_an_image_is_its_alt_text() {
        let result = document("<b>raw</b> ![alt text](https://example.test/image.png)");
        assert_eq!(text(&result.blocks), "<b>raw</b> alt text");
    }
    #[test]
    fn a_table_becomes_a_code_block_of_its_source() {
        let source = "| name | value |\n| --- | --- |\n| ế | `x` |";
        let result = document(source);
        assert_eq!(
            result.blocks,
            vec![Block::Code {
                language: None,
                text: source.into(),
                spans: vec![]
            }]
        );
    }
    #[test]
    fn input_over_the_limit_is_cut_on_a_character_boundary_and_marked_truncated() {
        // A definition consumes parser input but paints no text, making the input
        // cut observable independently of the much smaller display bound.
        let mut source = "[id]: /".to_owned();
        source.push_str(&"a".repeat(INPUT_LIMIT - 2 - source.len()));
        source.push('\n');
        assert_eq!(source.len(), INPUT_LIMIT - 1);
        source.push('ế');
        assert_eq!(prefix(&source, INPUT_LIMIT).len(), INPUT_LIMIT - 1);
        let result = document(&source);
        assert!(result.truncated);
        assert!(result.blocks.is_empty(), "{:?}", result.blocks);
    }
    fn assert_plain(source: &str) {
        let result = document(source);
        assert!(
            matches!(&result.blocks[0],Block::Paragraph(inlines) if matches!(&inlines[0],Inline::Text(value) if source.starts_with(value)))
        );
        assert_eq!(text(&result.blocks), prefix(source, PAINT_LIMIT));
    }
    #[test]
    fn ten_thousand_nested_quotes_parse_without_overflow() {
        assert_plain(&format!("{}leaf", "> ".repeat(10_000)));
    }
    #[test]
    fn ten_thousand_nested_list_levels_parse_without_overflow() {
        assert_plain(&format!("{}leaf", "- ".repeat(10_000)));
    }
    #[test]
    fn ten_thousand_nested_emphasis_markers_parse_without_overflow() {
        assert_plain(&format!("{}leaf{}", "*".repeat(10_000), "*".repeat(10_000)));
    }
    // Each shape hides nesting from a scan that guesses where code starts.
    fn hidden_nesting(levels: usize) -> [(&'static str, String); 4] {
        let quotes = "> ".repeat(levels);
        let stars = "*".repeat(2 * levels);
        [
            ("fence in a list item", format!("- x\n  ```\n{quotes}leaf")),
            (
                "backtick in an autolink",
                format!("<http://a`> {stars}leaf{stars} `"),
            ),
            (
                "backtick in raw html",
                format!("<span title=\"`\"> {stars}leaf{stars} `"),
            ),
            (
                "fence in an html comment",
                format!("<!--\n```\n-->\n\n{quotes}leaf"),
            ),
        ]
    }
    fn falls_back(source: &str) -> bool {
        document(source)
            == parse(&[Markup {
                kind: MarkupKind::PlainText,
                text: source.into(),
            }])
    }
    #[test]
    fn nesting_the_parser_reads_outside_code_falls_back_at_seventeen_levels() {
        let parsed = hidden_nesting(17)
            .iter()
            .filter(|(_, source)| !too_deep(source))
            .map(|(name, _)| *name)
            .collect::<Vec<_>>();
        assert!(parsed.is_empty(), "not rejected before parsing: {parsed:?}");
        let mut shapes = hidden_nesting(17).to_vec();
        shapes.push((
            "bare carriage return",
            format!("a\r{}leaf", "> ".repeat(17)),
        ));
        shapes.push((
            "list markers at line ends",
            (0..17)
                .map(|level| format!("{}-\n", "  ".repeat(level)))
                .collect(),
        ));
        let rendered = shapes
            .iter()
            .filter(|(_, source)| !falls_back(source))
            .map(|(name, _)| *name)
            .collect::<Vec<_>>();
        assert!(rendered.is_empty(), "rendered as markdown: {rendered:?}");
    }
    #[test]
    fn a_bare_carriage_return_survives_ten_thousand_levels() {
        assert!(falls_back(&format!("a\r{}leaf", "> ".repeat(10_000))));
    }
    #[test]
    fn a_fence_in_a_list_item_survives_ten_thousand_levels() {
        let [(_, source), ..] = hidden_nesting(10_000);
        assert!(falls_back(&source));
    }
    #[test]
    fn a_backtick_in_an_autolink_survives_ten_thousand_levels() {
        let [_, (_, source), ..] = hidden_nesting(10_000);
        assert!(falls_back(&source));
    }
    #[test]
    fn a_backtick_in_raw_html_survives_ten_thousand_levels() {
        let [_, _, (_, source), _] = hidden_nesting(10_000);
        assert!(falls_back(&source));
    }
    #[test]
    fn a_fence_in_an_html_comment_survives_ten_thousand_levels() {
        let [.., (_, source)] = hidden_nesting(10_000);
        assert!(falls_back(&source));
    }
    #[test]
    fn a_bare_carriage_return_ends_a_line_for_the_pre_scan() {
        assert!(too_deep(&format!("a\r{}leaf", "> ".repeat(17))));
    }
    // The parser's time grows faster than linearly with depth, so these stay
    // below the input cap; the stack they need grows linearly.
    const QUOTE_LEVELS: usize = 12_000;
    const LIST_LEVELS: usize = 2_000;
    const EMPHASIS_LEVELS: usize = 12_000;
    fn deep(levels: usize, before: &str, open: &str, close: &str, after: &str) -> String {
        format!(
            "{before}{}leaf{}{after}",
            open.repeat(levels),
            close.repeat(levels)
        )
    }
    // Parse, bound and drop on the markdown thread with the pre-scan skipped.
    fn without_the_pre_scan(source: &str) -> Document {
        let source = source.to_owned();
        futures::executor::block_on(on_parse_thread(move || {
            let mut builder = Builder {
                remaining: PAINT_LIMIT,
                truncated: false,
            };
            let blocks = markdown_blocks(&mut builder, &source);
            Document {
                blocks,
                truncated: builder.truncated,
            }
        }))
        .expect("the markdown thread finished the parse")
    }
    fn plain(source: &str) -> Document {
        parse(&[Markup {
            kind: MarkupKind::PlainText,
            text: source.into(),
        }])
    }
    #[test]
    fn deep_quotes_parse_on_the_markdown_thread_without_the_pre_scan() {
        let source = deep(QUOTE_LEVELS, "", "> ", "", "");
        assert_eq!(without_the_pre_scan(&source), plain(&source));
    }
    #[test]
    fn deep_lists_parse_on_the_markdown_thread_without_the_pre_scan() {
        let source = deep(LIST_LEVELS, "", "- ", "", "");
        assert_eq!(without_the_pre_scan(&source), plain(&source));
    }
    #[test]
    fn deep_emphasis_parses_on_the_markdown_thread_without_the_pre_scan() {
        let source = deep(EMPHASIS_LEVELS, "", "**", "**", "");
        assert_eq!(without_the_pre_scan(&source), plain(&source));
    }
    #[test]
    fn deep_emphasis_in_a_link_label_parses_on_the_markdown_thread_without_the_pre_scan() {
        let source = deep(EMPHASIS_LEVELS, "[", "**", "**", "](u)");
        assert_eq!(without_the_pre_scan(&source), plain(&source));
    }
    #[test]
    fn deep_emphasis_in_an_image_label_parses_on_the_markdown_thread_without_the_pre_scan() {
        // The label becomes flat alt text, so the tree stays shallow.
        let source = deep(EMPHASIS_LEVELS, "![", "**", "**", "](u)");
        assert_eq!(
            without_the_pre_scan(&source).blocks,
            vec![Block::Paragraph(vec![Inline::Text("leaf".into())])]
        );
    }
    #[test]
    fn sixteen_levels_parse_as_markdown_and_seventeen_as_plain_text() {
        let sixteen = format!("{}leaf", "> ".repeat(16));
        let mut result = document(&sixteen);
        for _ in 0..16 {
            let Block::Quote(nested) = result.blocks.remove(0) else {
                panic!("{:?}", result.blocks)
            };
            result.blocks = nested;
        }
        assert_eq!(text(&result.blocks), "leaf");
        assert_plain(&format!("{}leaf", "> ".repeat(17)));
    }
    #[test]
    fn an_indented_or_invalid_fence_cannot_hide_nested_markdown() {
        for opening in ["    ```\n", "```a`b\n"] {
            let nested = format!("{}leaf", "> ".repeat(17));
            let result = document(&format!("{opening}{nested}"));
            assert_eq!(
                result.blocks,
                vec![
                    Block::Paragraph(vec![Inline::Text(opening.trim_end_matches('\n').into())]),
                    Block::Paragraph(vec![Inline::Text(nested)]),
                ]
            );
        }
    }
    #[test]
    fn a_100_kb_documentation_builds_at_most_the_paint_limit() {
        let source = "ế".repeat(100_000 / 3 + 1);
        let result = document(&source);
        let visible = text(&result.blocks);
        assert!(visible.len() <= PAINT_LIMIT);
        assert_eq!(visible, prefix(&source, PAINT_LIMIT));
        assert!(source.is_char_boundary(visible.len()));
        assert!(result.truncated);
        let result = parse(&[
            Markup {
                kind: MarkupKind::PlainText,
                text: "a".repeat(PAINT_LIMIT - 1),
            },
            Markup {
                kind: MarkupKind::PlainText,
                text: "ế".repeat(100),
            },
        ]);
        assert!(text(&result.blocks).len() <= PAINT_LIMIT);
        assert!(result.truncated);
    }

    #[test]
    fn paint_truncation_stops_before_later_markup() {
        let before = "a".repeat(PAINT_LIMIT - 1);
        let result = parse(&[
            Markup {
                kind: MarkupKind::PlainText,
                text: before.clone(),
            },
            Markup {
                kind: MarkupKind::PlainText,
                text: "ế".into(),
            },
            Markup {
                kind: MarkupKind::PlainText,
                text: "z".into(),
            },
        ]);
        assert_eq!(text(&result.blocks), before);
        assert!(result.truncated);
    }

    #[test]
    fn tsserver_jsdoc_tags_survive() {
        // Untouched contents.value from the pinned server (TypeScript 5.9.3),
        // hovering this project's double(reading) documentation example.
        const HOVER: &str = "\n```typescript\nfunction double(reading: number): number\n```\nScale a reading.\n\n*@param* `reading` — original measurement  \n\n*@returns* — doubled measurement";
        let result = document(HOVER);
        assert_eq!(
            result.blocks[0],
            Block::Code {
                language: Some("typescript".into()),
                text: "function double(reading: number): number".into(),
                spans: vec![]
            }
        );
        let documentation = text(&result.blocks[1..]);
        for expected in [
            "@param",
            "reading",
            "original measurement",
            "@returns",
            "doubled measurement",
        ] {
            assert!(
                documentation.contains(expected),
                "{documentation:?} missing {expected:?}"
            );
        }
    }
}

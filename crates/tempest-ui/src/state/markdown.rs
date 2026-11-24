//! Bounded documentation model, parsed on one dedicated thread.
use markdown::{ParseOptions, mdast::Node};
use std::{
    collections::HashMap,
    ops::Range,
    sync::{OnceLock, mpsc},
};
use tempest_lsp::hover::{Markup, MarkupKind};
use tempest_syntax::Token;

// The largest input whose worst case of every known shape parses in at most
// 0.25 s in a release build, measured; tables cost the most as input grows.
pub const INPUT_LIMIT: usize = 16_384;
pub const DEPTH_LIMIT: usize = 16;
pub const PAINT_LIMIT: usize = 16_384;
pub const MARKER_LIMIT: usize = 1_000;
pub const LINE_LIMIT: usize = 1_000;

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

// The parser's time grows with its events times the open nesting, and every
// nesting level starts at one of these characters, so a linear count and the
// line cap bound the parse whatever the pre-scan misses. Code is not excluded.
// A source within the allowance takes its markers from it.
fn over_marker_budget(text: &str, markers_left: &mut usize) -> bool {
    let mut markers = text
        .bytes()
        .filter(|b| matches!(b, b'*' | b'_' | b'~' | b'[' | b'!' | b'>'))
        .count();
    for line in text.split(['\n', '\r']) {
        let bytes = line.as_bytes();
        let mut at = 0;
        loop {
            while bytes.get(at).is_some_and(|b| matches!(b, b' ' | b'\t')) {
                at += 1;
            }
            let marker = at;
            if bytes.get(at) == Some(&b'>') {
                at += 1;
                continue;
            }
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
                    break;
                }
                at += 1;
            }
            if !bytes.get(at).is_none_or(u8::is_ascii_whitespace) {
                break;
            }
            // A star is already in the count above.
            markers += usize::from(bytes[marker] != b'*');
        }
        if markers > *markers_left {
            return true;
        }
    }
    *markers_left -= markers;
    false
}

// The parser's time grows with the square of the line count, so a source is cut
// after its first `limit` lines. Returns the kept text and the lines it holds.
fn first_lines(text: &str, limit: usize) -> (&str, usize) {
    if limit == 0 {
        return ("", 0);
    }
    let bytes = text.as_bytes();
    let mut lines = 0;
    for (at, byte) in bytes.iter().enumerate() {
        // A bare carriage return ends a line for the parser too.
        if *byte == b'\n' || (*byte == b'\r' && bytes.get(at + 1) != Some(&b'\n')) {
            lines += 1;
            if lines == limit {
                return (&text[..=at], lines);
            }
        }
    }
    let unterminated = !text.is_empty() && !text.ends_with(['\n', '\r']);
    (text, lines + usize::from(unterminated))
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

fn parse_thread() -> mpsc::Sender<Job> {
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
}

fn on_parse_thread<T: Send + 'static>(
    job: impl FnOnce() -> T + Send + 'static,
) -> impl Future<Output = Option<T>> + Send + 'static {
    static JOBS: OnceLock<mpsc::Sender<Job>> = OnceLock::new();
    on_thread(JOBS.get_or_init(parse_thread), job)
}

fn on_thread<T: Send + 'static>(
    jobs: &mpsc::Sender<Job>,
    job: impl FnOnce() -> T + Send + 'static,
) -> impl Future<Output = Option<T>> + Send + 'static {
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
    let parsed = parse_together([markup]);
    async move {
        let [document] = parsed.await;
        document
    }
}

/// Parse and color one document in the same job on the markdown thread.
pub fn parse_colored(markup: Vec<Markup>) -> impl Future<Output = Document> + Send + 'static {
    let parsed = on_parse_thread(move || {
        let mut caps = Caps {
            input_left: INPUT_LIMIT,
            lines_left: LINE_LIMIT,
            markers_left: MARKER_LIMIT,
        };
        let mut document = parse_here(&markup, &mut caps);
        color_code_blocks(&mut document);
        document
    });
    async move { parsed.await.unwrap_or_default() }
}

/// Parse the documents of one reply under one set of input, line and marker caps, so
/// the reply costs at most one worst case on the markdown thread.
pub fn parse_together<const N: usize>(
    documents: [Vec<Markup>; N],
) -> impl Future<Output = [Document; N]> + Send + 'static {
    let parsed = on_parse_thread(move || {
        let mut caps = Caps {
            input_left: INPUT_LIMIT,
            lines_left: LINE_LIMIT,
            markers_left: MARKER_LIMIT,
        };
        documents.map(|markup| parse_here(&markup, &mut caps))
    });
    async move {
        parsed
            .await
            .unwrap_or_else(|| std::array::from_fn(|_| Document::default()))
    }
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

struct Caps {
    input_left: usize,
    lines_left: usize,
    markers_left: usize,
}

fn parse_here(markup: &[Markup], caps: &mut Caps) -> Document {
    #[cfg(test)]
    tests::observe_parse(markup);
    let mut builder = Builder {
        remaining: PAINT_LIMIT,
        truncated: false,
    };
    let Caps {
        input_left,
        lines_left,
        markers_left,
    } = caps;
    let mut blocks = Vec::new();
    for markup in markup {
        if builder.remaining == 0 {
            builder.truncated = true;
            break;
        }
        let mut source = prefix(&markup.text, *input_left);
        if matches!(markup.kind, MarkupKind::Markdown) {
            let lines;
            (source, lines) = first_lines(source, *lines_left);
            *lines_left -= lines;
        }
        *input_left -= source.len();
        builder.truncated |= source.len() < markup.text.len();
        match &markup.kind {
            MarkupKind::PlainText => blocks.extend(builder.plain(source)),
            MarkupKind::Code(language) => blocks.push(Block::Code {
                language: Some(language.clone()),
                text: builder.text(source),
                spans: Vec::new(),
            }),
            MarkupKind::Markdown
                if over_marker_budget(source, markers_left) || too_deep(source) =>
            {
                blocks.extend(builder.plain(source))
            }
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
                    #[cfg(test)]
                    tests::observe_coloring(text);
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

/// The style of one byte range of a paragraph's text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub len: usize,
    pub code: bool,
    pub strong: bool,
    pub italic: bool,
    /// The paragraph's link this range belongs to.
    pub link: Option<usize>,
}
/// A paragraph flattened into one string with styled ranges, so the platform text layout
/// wraps all of it, including bold, italic, code, link labels and text with no spaces.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Paragraph {
    pub text: String,
    pub spans: Vec<Span>,
    /// Each link's element number, byte range and target.
    pub links: Vec<(usize, Range<usize>, String)>,
}
impl Paragraph {
    /// Flattens `inlines`, numbering each inline from `index` as the painted elements are.
    pub fn new(inlines: &[Inline], strong: bool, index: &mut usize) -> Self {
        let mut paragraph = Self::default();
        paragraph.push(inlines, strong, false, None, index);
        paragraph
    }
    fn push(
        &mut self,
        inlines: &[Inline],
        strong: bool,
        italic: bool,
        link: Option<usize>,
        index: &mut usize,
    ) {
        for inline in inlines {
            let id = *index;
            *index += 1;
            match inline {
                Inline::Strong(children) => self.push(children, true, italic, link, index),
                Inline::Emphasis(children) => self.push(children, strong, true, link, index),
                Inline::Link { text, url } => {
                    let start = self.text.len();
                    let number = self.links.len();
                    self.links.push((id, start..start, url.clone()));
                    self.push(text, strong, italic, Some(number), index);
                    self.links[number].1.end = self.text.len();
                }
                Inline::Break => self.run("\n".into(), false, strong, italic, link),
                Inline::Text(text) => self.run(soft(text), false, strong, italic, link),
                Inline::Code(text) => self.run(soft(text), true, strong, italic, link),
            }
        }
    }
    fn run(&mut self, text: String, code: bool, strong: bool, italic: bool, link: Option<usize>) {
        if text.is_empty() {
            return;
        }
        self.text.push_str(&text);
        let span = Span {
            len: text.len(),
            code,
            strong,
            italic,
            link,
        };
        match self.spans.last_mut() {
            Some(last)
                if Span {
                    len: last.len,
                    ..span
                } == *last =>
            {
                last.len += span.len
            }
            _ => self.spans.push(span),
        }
    }
}

// A line ending in text is a soft break and reads as a space; only a hard break ends a line.
fn soft(text: &str) -> String {
    text.replace(['\n', '\r'], " ")
}

#[cfg(test)]
pub(crate) mod tests {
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
    fn a_column_zero_fence_after_an_indented_fence_cannot_hide_nested_markdown() {
        // The indented fence opens code the scan does not track, so the column-0
        // fence closes it and the quotes after it are markdown.
        assert!(matches!(
            &document(" ~~~\n~~~\n> leaf").blocks[..],
            [Block::Code { .. }, Block::Quote(_)]
        ));
        assert!(too_deep(&format!(" ~~~\n~~~\n{}leaf", "> ".repeat(17))));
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
    // Parse, bound and drop on a markdown thread of its own with the pre-scan
    // skipped, so a long parse never queues the shared thread's other jobs.
    // Runs the job on its own markdown thread; returns its result and its CPU time there.
    fn timed<T: Send + 'static>(
        job: impl FnOnce() -> T + Send + 'static,
    ) -> (T, std::time::Duration) {
        fn cpu_time() -> std::time::Duration {
            let mut now = libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            };
            // SAFETY: `now` is a valid, writable timespec.
            let status = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut now) };
            assert_eq!(status, 0);
            std::time::Duration::new(now.tv_sec as u64, now.tv_nsec as u32)
        }
        futures::executor::block_on(on_thread(&parse_thread(), move || {
            let start = cpu_time();
            let result = job();
            (result, cpu_time() - start)
        }))
        .expect("the markdown thread finished the parse")
    }
    fn parsed_without_the_pre_scan(source: &str) -> (Document, std::time::Duration) {
        let source = source.to_owned();
        timed(move || {
            let mut builder = Builder {
                remaining: PAINT_LIMIT,
                truncated: false,
            };
            let blocks = markdown_blocks(&mut builder, &source);
            Document {
                blocks,
                truncated: builder.truncated,
            }
        })
    }
    fn without_the_pre_scan(source: &str) -> Document {
        parsed_without_the_pre_scan(source).0
    }
    fn plain(source: &str) -> Document {
        parse(&[Markup {
            kind: MarkupKind::PlainText,
            text: source.into(),
        }])
    }
    pub(crate) static PARSE_OBSERVER: std::sync::Mutex<
        Option<(String, mpsc::Sender<std::thread::ThreadId>)>,
    > = std::sync::Mutex::new(None);

    pub(crate) static COLOR_OBSERVER: std::sync::Mutex<
        Option<(String, mpsc::Sender<std::thread::ThreadId>)>,
    > = std::sync::Mutex::new(None);

    pub(super) fn observe_coloring(text: &str) {
        let observer = COLOR_OBSERVER.lock().unwrap();
        if let Some((source, observed)) = observer.as_ref()
            && source == text
        {
            observed.send(std::thread::current().id()).unwrap();
        }
    }

    pub(super) fn observe_parse(markup: &[Markup]) {
        let observer = PARSE_OBSERVER.lock().unwrap();
        if let Some((source, observed)) = observer.as_ref()
            && markup.iter().any(|markup| &markup.text == source)
        {
            observed.send(std::thread::current().id()).unwrap();
        }
    }

    #[test]
    fn a_reply_parses_in_order_on_the_named_markdown_thread() {
        let dedicated = futures::executor::block_on(on_parse_thread(|| {
            assert_eq!(std::thread::current().name(), Some("markdown"));
            std::thread::current().id()
        }))
        .unwrap();
        let source = "*observe the reply parse thread*".to_owned();
        let (observed, parsed_on) = mpsc::channel();
        *PARSE_OBSERVER.lock().unwrap() = Some((source.clone(), observed));
        let [document] = futures::executor::block_on(parse_together([vec![Markup {
            kind: MarkupKind::Markdown,
            text: source,
        }]]));
        *PARSE_OBSERVER.lock().unwrap() = None;
        assert_eq!(
            parsed_on
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap(),
            dedicated,
            "the reply must actually parse on the dedicated markdown thread"
        );
        assert_eq!(text(&document.blocks), "observe the reply parse thread");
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
    // Every recursive shape at both limits, its lines as long as an input of
    // `limit` bytes allows, with lazy continuation lines under the deepest level,
    // plus the shapes whose cost grows with size alone: tables and backtick runs.
    fn worst_cases(limit: usize) -> Vec<(String, String)> {
        let fill = |head: &str, short: bool, tail: &str| {
            let room = limit - head.len() - tail.len() - LINE_LIMIT;
            let width = if short { 1 } else { room / (LINE_LIMIT - 1) };
            let line = format!("{}\n", &"a ".repeat(width.div_ceil(2))[..width]);
            format!("{head}\n{}{tail}", line.repeat(LINE_LIMIT - 2))
        };
        let markers = MARKER_LIMIT;
        let half = markers / 2;
        let shapes = [
            ("text", "a".to_owned(), String::new()),
            (
                "quotes",
                format!("{}a", "> ".repeat(markers)),
                String::new(),
            ),
            ("lists", format!("{}a", "- ".repeat(markers)), String::new()),
            (
                "ordered lists",
                format!("{}a", "1. ".repeat(markers)),
                String::new(),
            ),
            (
                "emphasis in lists",
                format!("{}{}a", "- ".repeat(half), "*".repeat(half / 2)),
                "*".repeat(half / 2),
            ),
            (
                "emphasis",
                format!("{}a", "*".repeat(half)),
                "*".repeat(half),
            ),
            (
                "strikethrough",
                format!("{}a", "~".repeat(half)),
                "~".repeat(half),
            ),
            (
                "emphasis in a link label",
                format!("[{}a", "*".repeat(half - 1)),
                format!("{}](u)", "*".repeat(half - 1)),
            ),
            (
                "emphasis in an image label",
                format!("![{}a", "*".repeat(half - 2)),
                format!("{}](u)", "*".repeat(half - 1)),
            ),
            ("link labels", "[".repeat(markers), String::new()),
        ];
        let mut cases = vec![(
            "indented lists".to_owned(),
            (0..LINE_LIMIT)
                .map(|level| format!("{}- a\n", "  ".repeat(level)))
                .scan(0, |length, line| {
                    *length += line.len();
                    (*length <= limit).then_some(line)
                })
                .collect(),
        )];
        for (name, head, tail) in shapes {
            cases.push((format!("{name}, short lines"), fill(&head, true, &tail)));
            cases.push((format!("{name}, long lines"), fill(&head, false, &tail)));
        }
        let row = |columns: usize| format!("{}\n", "|b".repeat(columns));
        for columns in [2, 40, 500] {
            let rows = (limit / row(columns).len() - 2).min(LINE_LIMIT - 2);
            let table = format!("{}{}\n", row(columns), "|-".repeat(columns));
            cases.push((
                format!("table, {columns} columns"),
                table + &row(columns).repeat(rows),
            ));
        }
        for tables in [1, 5] {
            let columns = (limit / tables - 1) / 6 - 1;
            let table = format!("{}{}\n", row(columns), "|-".repeat(columns)) + &row(columns);
            cases.push((
                format!("{tables} wide tables"),
                vec![table; tables].join("\n"),
            ));
        }
        for separator in [" ", "\n"] {
            let runs = (1..)
                .map(|length| "`".repeat(length) + separator)
                .scan(0, |length, run| {
                    *length += run.len();
                    (*length <= limit).then_some(run)
                })
                .collect();
            cases.push((format!("backtick runs, {separator:?} apart"), runs));
        }
        cases
    }
    #[test]
    fn the_worst_case_under_both_limits_parses_in_bounded_time() {
        let bound =
            std::time::Duration::from_millis(if cfg!(debug_assertions) { 5_000 } else { 500 });
        for (name, source) in worst_cases(INPUT_LIMIT) {
            assert!(
                !over_marker_budget(&source, &mut { MARKER_LIMIT }),
                "{name} is over the marker budget"
            );
            assert_eq!(
                first_lines(&source, LINE_LIMIT).0,
                source,
                "{name} is over the line cap"
            );
            assert!(source.len() <= INPUT_LIMIT, "{name} is over the input cap");
            let (_, elapsed) = parsed_without_the_pre_scan(&source);
            assert!(elapsed <= bound, "{name} took {elapsed:?}");
        }
    }
    #[test]
    fn the_worst_case_parses_within_the_target_on_the_production_path() {
        let bound =
            std::time::Duration::from_millis(if cfg!(debug_assertions) { 5_000 } else { 250 });
        for (name, source) in worst_cases(INPUT_LIMIT) {
            let (_, elapsed) = timed(move || {
                parse_here(
                    &[Markup {
                        kind: MarkupKind::Markdown,
                        text: source,
                    }],
                    &mut Caps {
                        input_left: INPUT_LIMIT,
                        lines_left: LINE_LIMIT,
                        markers_left: MARKER_LIMIT,
                    },
                )
            });
            assert!(elapsed <= bound, "{name} took {elapsed:?}");
        }
    }
    #[test]
    fn a_document_over_the_marker_budget_falls_back_to_plain_text() {
        let at_budget = "*a* ".repeat(MARKER_LIMIT / 2);
        assert!(!falls_back(&at_budget));
        for source in [
            format!("{at_budget}!"),
            format!("```\n{}\n```\n\n*doc*", "_".repeat(MARKER_LIMIT + 1)),
            format!("*doc*\n{}", "- a\n".repeat(MARKER_LIMIT - 1)),
        ] {
            assert!(!too_deep(&source));
            assert!(falls_back(&source), "{source:?}");
        }
    }
    #[test]
    fn the_documents_of_one_reply_share_one_marker_allowance() {
        let at_budget = "*a* ".repeat(MARKER_LIMIT / 2);
        let markdown = || {
            vec![Markup {
                kind: MarkupKind::Markdown,
                text: at_budget.clone(),
            }]
        };
        let [first, second] = futures::executor::block_on(parse_together([markdown(), markdown()]));
        assert!(
            first != plain(&at_budget),
            "the first document lost its markdown"
        );
        assert!(
            second == plain(&at_budget),
            "the second document parsed on a fresh marker allowance"
        );
    }
    #[test]
    fn a_document_over_the_line_cap_is_cut_and_marked_truncated() {
        let within = "# a\r\n".repeat(LINE_LIMIT);
        let result = document(&within);
        assert!(!result.truncated);
        assert_eq!(result.blocks.len(), LINE_LIMIT);
        assert_eq!(text(&result.blocks), "a".repeat(LINE_LIMIT));
        let result = document(&format!("{within}z"));
        assert!(result.truncated);
        assert_eq!(text(&result.blocks), "a".repeat(LINE_LIMIT));
        let markdown = |text: String| Markup {
            kind: MarkupKind::Markdown,
            text,
        };
        let result = parse(&[
            markdown("# a\r".repeat(LINE_LIMIT - 1)),
            markdown("# b\nc".into()),
            markdown("d".into()),
        ]);
        assert!(result.truncated);
        assert_eq!(
            text(&result.blocks),
            format!("{}b", "a".repeat(LINE_LIMIT - 1))
        );
    }
    #[test]
    fn a_paragraph_is_one_text_with_styled_ranges() {
        let model = document(
            "Use `load`, **bold *both*** and [the *ref*](https://example.test)\nnext\\\nline",
        );
        let Block::Paragraph(inlines) = &model.blocks[0] else {
            panic!("{model:?}")
        };
        let mut index = 0;
        let paragraph = Paragraph::new(inlines, false, &mut index);
        assert_eq!(paragraph.text, "Use load, bold both and the ref next\nline");
        let style = |span: &Span| (span.len, span.code, span.strong, span.italic, span.link);
        assert_eq!(
            paragraph.spans.iter().map(style).collect::<Vec<_>>(),
            [
                (4, false, false, false, None),
                (4, true, false, false, None),
                (2, false, false, false, None),
                (5, false, true, false, None),
                (4, false, true, true, None),
                (5, false, false, false, None),
                (4, false, false, false, Some(0)),
                (3, false, false, true, Some(0)),
                (10, false, false, false, None),
            ]
        );
        let (id, range, url) = &paragraph.links[0];
        assert_eq!(&paragraph.text[range.clone()], "the ref");
        assert_eq!(url, "https://example.test");
        assert_eq!(*id, 8);
        assert_eq!(index, 15);
    }
    #[test]
    fn a_soft_break_between_styled_runs_reads_as_a_space() {
        let model = document("**one**\n**two**");
        let Block::Paragraph(inlines) = &model.blocks[0] else {
            panic!("{model:?}")
        };
        assert_eq!(inlines[1], Inline::Text("\n".into()));
        assert_eq!(Paragraph::new(inlines, false, &mut 0).text, "one two");
    }
}

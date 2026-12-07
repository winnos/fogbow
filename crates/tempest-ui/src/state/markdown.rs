//! Bounded documentation model, parsed on one dedicated thread.
use markdown::{ParseOptions, mdast::Node};
#[cfg(test)]
use std::sync::mpsc;
use std::{
    collections::{HashMap, VecDeque},
    ops::Range,
    sync::{Arc, Condvar, Mutex, OnceLock},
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Feature {
    Hover,
    Signature,
    Completion,
    AgentTail(u64),
    #[cfg(test)]
    Test,
}

/// Capture the calling UI thread before moving work to an executor.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Caller(std::thread::ThreadId);

impl Caller {
    pub(crate) fn current() -> Self {
        Self(std::thread::current().id())
    }

    pub(crate) fn hover(self, markup: Vec<Markup>) -> impl Future<Output = Document> + Send {
        single_document((self, Feature::Hover), markup, false)
    }

    pub(crate) fn signature(
        self,
        parameter: Option<Markup>,
        documentation: Option<Markup>,
    ) -> impl Future<Output = [Document; 2]> + Send {
        // The parameter has at most one part, so its input use is known before parsing.
        submit_documents(
            (self, Feature::Signature),
            [parameter, documentation].map(|markup| markup.into_iter().collect()),
            false,
        )
    }

    /// Parse and color completion documentation in the same worker job.
    pub(crate) fn completion(self, markup: Vec<Markup>) -> impl Future<Output = Document> + Send {
        single_document((self, Feature::Completion), markup, true)
    }
}

type Source = (Caller, Feature);

struct Slot {
    source: Source,
    submission: Arc<()>,
    job: Option<Job>,
}

#[derive(Default)]
struct Queue {
    pending: Mutex<VecDeque<Slot>>,
    ready: Condvar,
}

impl Queue {
    fn submit<T: Send + 'static, F: FnOnce() -> T + Send + 'static>(
        self: &Arc<Self>,
        source: Source,
        prepare: impl FnOnce() -> F,
    ) -> impl Future<Output = Option<T>> + Send + 'static {
        let (reply, answer) = futures::channel::oneshot::channel();
        let submission = Arc::new(());
        let cancel = Cancel {
            queue: self.clone(),
            submission: submission.clone(),
        };
        let replaced = {
            let mut pending = self.pending.lock().unwrap();
            let replaced = pending
                .iter()
                .position(|slot| slot.source == source)
                .and_then(|index| pending.remove(index));
            // Reserve the new submission's place while its bounded input is prepared.
            pending.push_back(Slot {
                source,
                submission: submission.clone(),
                job: None,
            });
            replaced
        };
        // Dropping a reply may wake its caller. Do it outside the queue lock.
        drop(replaced);
        let run = prepare();
        if let Some(slot) = self
            .pending
            .lock()
            .unwrap()
            .iter_mut()
            .find(|slot| Arc::ptr_eq(&slot.submission, &submission))
        {
            slot.job = Some(Box::new(move || {
                let _ = reply.send(run());
            }));
        }
        self.ready.notify_one();
        async move {
            let _cancel = cancel;
            answer.await.ok()
        }
    }

    fn take(&self) -> Job {
        let mut pending = self
            .ready
            .wait_while(self.pending.lock().unwrap(), |pending| {
                pending.front().is_none_or(|slot| slot.job.is_none())
            })
            .unwrap();
        pending.pop_front().unwrap().job.unwrap()
    }
}

struct Cancel {
    queue: Arc<Queue>,
    submission: Arc<()>,
}

impl Drop for Cancel {
    fn drop(&mut self) {
        let canceled = {
            let mut pending = self.queue.pending.lock().unwrap();
            pending
                .iter()
                .position(|slot| Arc::ptr_eq(&slot.submission, &self.submission))
                .and_then(|index| pending.remove(index))
        };
        if canceled.is_some() {
            self.queue.ready.notify_one();
        }
    }
}

fn spawn_parser(run: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .name("markdown".into())
        .stack_size(PARSE_STACK)
        .spawn(run)
        .expect("start the markdown thread");
}

fn parse_queue() -> &'static Arc<Queue> {
    static QUEUE: OnceLock<Arc<Queue>> = OnceLock::new();
    QUEUE.get_or_init(|| {
        let queue = Arc::new(Queue::default());
        let worker = queue.clone();
        spawn_parser(move || {
            loop {
                let job = worker.take();
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
            }
        });
        queue
    })
}

struct Prepared {
    markup: PreparedMarkup,
    truncated: bool,
}

enum PreparedMarkup {
    Single(Option<Markup>),
    Multiple(Box<[Markup]>),
}

impl PreparedMarkup {
    fn parts(&self) -> &[Markup] {
        match self {
            Self::Single(part) => part.as_slice(),
            Self::Multiple(parts) => parts,
        }
    }
}

fn prepare(markup: Vec<Markup>, input_left: &mut usize, lines_left: &mut usize) -> Prepared {
    let mut parts = Vec::new();
    let mut truncated = false;
    for part in markup {
        // A single part lives inline in the job. A multipart reply needs a
        // separate allocation covering all its parts, including the first.
        let slots = match parts.len() {
            0 => 0,
            1 => 2,
            _ => 1,
        };
        let Some(remaining) = input_left.checked_sub(slots * size_of::<Markup>()) else {
            truncated = true;
            break;
        };
        *input_left = remaining;
        let source = take_input(&part, input_left, lines_left);
        truncated = source.len() < part.text.len();
        let text = if part.text.capacity() == source.len() {
            part.text
        } else {
            // Truncation alone would keep the original allocation in the slot.
            source.to_owned()
        };
        let kind = match part.kind {
            MarkupKind::Code(language) => {
                // Keep the body when its language label does not fit.
                let language = if language.len() <= *input_left {
                    *input_left -= language.len();
                    language.into_boxed_str().into_string()
                } else {
                    String::new()
                };
                MarkupKind::Code(language)
            }
            kind => kind,
        };
        parts.push(Markup { kind, text });
        if truncated {
            break;
        }
    }
    Prepared {
        markup: if parts.len() <= 1 {
            PreparedMarkup::Single(parts.pop())
        } else {
            PreparedMarkup::Multiple(parts.into_boxed_slice())
        },
        truncated,
    }
}

fn single_document(
    source: Source,
    markup: Vec<Markup>,
    color: bool,
) -> impl Future<Output = Document> + Send + 'static {
    let parsed = submit_documents(source, [markup], color);
    async move {
        let [document] = parsed.await;
        document
    }
}

fn submit_documents<const N: usize>(
    source: Source,
    documents: [Vec<Markup>; N],
    color: bool,
) -> impl Future<Output = [Document; N]> + Send + 'static {
    let parsed = submit_bounded_documents(source, documents, color);
    async move {
        parsed
            .await
            .unwrap_or_else(|| std::array::from_fn(|_| Document::default()))
    }
}

pub(crate) fn parse_agent_tail(
    owner: u64,
    text: String,
) -> impl Future<Output = Option<Document>> + Send + 'static {
    let parsed = submit_bounded_documents(
        (Caller::current(), Feature::AgentTail(owner)),
        [vec![Markup {
            kind: MarkupKind::Markdown,
            text,
        }]],
        true,
    );
    async move {
        let [document] = parsed.await?;
        Some(document)
    }
}

thread_local! {
    pub(crate) static AGENT_HIGHLIGHT_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static AGENT_PARSE_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn submit_bounded_documents<const N: usize>(
    source: Source,
    documents: [Vec<Markup>; N],
    color: bool,
) -> impl Future<Output = Option<[Document; N]>> + Send + 'static {
    parse_queue().submit(source, move || {
        let mut input_left = INPUT_LIMIT;
        let mut lines_left = LINE_LIMIT;
        let documents = documents.map(|markup| prepare(markup, &mut input_left, &mut lines_left));
        move || {
            #[cfg(test)]
            let _cpu = tests::JobCpuTimer::start();
            let agent_tail = matches!(source.1, Feature::AgentTail(_));
            if agent_tail {
                AGENT_PARSE_CALLS.set(AGENT_PARSE_CALLS.get() + 1);
            }
            let mut markers_left = MARKER_LIMIT;
            let mut documents = documents.map(|prepared| {
                let mut document =
                    parse_parts(prepared.markup.parts(), &mut markers_left, |part| {
                        (&part.text, false)
                    });
                document.truncated |= prepared.truncated;
                document
            });
            if color {
                if agent_tail {
                    AGENT_HIGHLIGHT_CALLS.set(AGENT_HIGHLIGHT_CALLS.get() + 1);
                }
                color_code_documents(&mut documents);
            }
            documents
        }
    })
}

#[cfg(test)]
fn on_parse_thread<T: Send + 'static>(
    job: impl FnOnce() -> T + Send + 'static,
) -> impl Future<Output = Option<T>> + Send + 'static {
    parse_queue().submit((Caller::current(), Feature::Test), || job)
}

#[cfg(test)]
pub fn parse(markup: Vec<Markup>) -> impl Future<Output = Document> + Send + 'static {
    single_document((Caller::current(), Feature::Test), markup, false)
}

#[cfg(test)]
fn parse_together<const N: usize>(
    documents: [Vec<Markup>; N],
) -> impl Future<Output = [Document; N]> + Send + 'static {
    submit_documents((Caller::current(), Feature::Test), documents, false)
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

#[cfg(test)]
struct Caps {
    input_left: usize,
    lines_left: usize,
    markers_left: usize,
}

fn take_input<'a>(markup: &'a Markup, input_left: &mut usize, lines_left: &mut usize) -> &'a str {
    let mut source = prefix(&markup.text, *input_left);
    if matches!(markup.kind, MarkupKind::Markdown) {
        let (kept, lines) = first_lines(source, *lines_left);
        source = kept;
        *lines_left -= lines;
    }
    *input_left -= source.len();
    source
}

#[cfg(test)]
fn parse_here(markup: &[Markup], caps: &mut Caps) -> Document {
    parse_parts(markup, &mut caps.markers_left, |part| {
        let source = take_input(part, &mut caps.input_left, &mut caps.lines_left);
        (source, source.len() < part.text.len())
    })
}

fn parse_parts<'a>(
    markup: &'a [Markup],
    markers_left: &mut usize,
    mut input: impl FnMut(&'a Markup) -> (&'a str, bool),
) -> Document {
    #[cfg(test)]
    tests::observe_parse(markup);
    let mut builder = Builder {
        remaining: PAINT_LIMIT,
        truncated: false,
    };
    let mut blocks = Vec::new();
    for markup in markup {
        if builder.remaining == 0 {
            builder.truncated = true;
            break;
        }
        let (source, truncated) = input(markup);
        builder.truncated |= truncated;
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
        if truncated {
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
    color_code_documents(std::slice::from_mut(document));
}

pub(crate) fn color_code_documents(documents: &mut [Document]) {
    use tempest_syntax::{Highlighter, LanguageConfig};

    fn fence_language(tag: &str) -> Option<&'static LanguageConfig> {
        if tag == "jsx" {
            return tempest_syntax::language_for_path("code.jsx");
        }
        let languages = tempest_syntax::languages();
        languages
            .iter()
            .find(|language| language.id == tag)
            .or_else(|| {
                languages
                    .iter()
                    .find(|language| language.extensions.contains(&tag))
            })
    }

    fn blocks(
        children: &mut [Block],
        highlighters: &mut HashMap<&'static str, Option<Highlighter>>,
    ) {
        for block in children {
            match block {
                Block::Code {
                    language: Some(language),
                    text,
                    spans,
                } if text.len() <= 20_000 => {
                    #[cfg(test)]
                    tests::observe_coloring(text);
                    let Some(config) = fence_language(language) else {
                        continue;
                    };
                    let buffer = tempest_text::Buffer::new(text.as_str());
                    let highlighter = highlighters
                        .entry(config.lsp_language_id)
                        .or_insert_with(|| Highlighter::new(config).ok());
                    if let (Ok(syntax), Some(highlighter)) = (
                        tempest_syntax::SyntaxState::new(config, &buffer),
                        highlighter,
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
                        blocks(item, highlighters);
                    }
                }
                Block::Quote(children) => blocks(children, highlighters),
                _ => (),
            }
        }
    }
    let mut highlighters = HashMap::new();
    for document in documents {
        blocks(&mut document.blocks, &mut highlighters);
    }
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
    use std::{
        sync::atomic::{AtomicUsize, Ordering::SeqCst},
        time::Duration,
    };

    const WAIT: Duration = Duration::from_secs(8);
    const FEATURES: [Feature; 3] = [Feature::Hover, Feature::Signature, Feature::Completion];

    fn retained_capacity(prepared: &Prepared) -> usize {
        let multipart = match &prepared.markup {
            PreparedMarkup::Single(_) => 0,
            PreparedMarkup::Multiple(parts) => size_of_val(parts.as_ref()),
        };
        multipart
            + prepared
                .markup
                .parts()
                .iter()
                .map(|part| {
                    part.text.capacity()
                        + match &part.kind {
                            MarkupKind::Code(language) => language.capacity(),
                            _ => 0,
                        }
                })
                .sum::<usize>()
    }

    struct RetainedInput {
        bytes: Arc<AtomicUsize>,
        markup: Prepared,
    }

    impl RetainedInput {
        fn new(size: usize, bytes: Arc<AtomicUsize>) -> Self {
            let markup = prepare(
                vec![
                    Markup {
                        kind: MarkupKind::Code("ts".into()),
                        text: "let x = 1".into(),
                    },
                    Markup {
                        kind: MarkupKind::Markdown,
                        text: "x".repeat(size),
                    },
                ],
                &mut { INPUT_LIMIT },
                &mut { LINE_LIMIT },
            );
            let retained = Self { bytes, markup };
            retained.bytes.fetch_add(retained.capacity(), SeqCst);
            retained
        }

        fn capacity(&self) -> usize {
            retained_capacity(&self.markup)
        }
    }

    impl Drop for RetainedInput {
        fn drop(&mut self) {
            self.bytes.fetch_sub(self.capacity(), SeqCst);
        }
    }

    #[test]
    fn pending_markdown_jobs_do_not_grow_with_blocked_cycles() {
        use futures::FutureExt;

        for size in [INPUT_LIMIT, 100_000] {
            for cycles in [1, 2, 4] {
                let queue = Arc::new(Queue::default());
                let bytes = Arc::new(AtomicUsize::new(0));
                let caller = Caller::current();
                let (release, blocked) = mpsc::channel();
                let blocker = queue.submit((caller, Feature::Test), || {
                    move || {
                        let _ = blocked.recv();
                    }
                });
                spawn_parser(queue.take());
                let order = Arc::new(Mutex::new(Vec::new()));
                let submit = |index| {
                    let bytes = bytes.clone();
                    let order = order.clone();
                    queue.submit((caller, FEATURES[index]), move || {
                        let retained = RetainedInput::new(size, bytes);
                        move || {
                            let _retained = retained;
                            order.lock().unwrap().push(index);
                        }
                    })
                };
                let mut latest = [None, None, None];
                let mut peak_jobs = 0;
                let mut peak_bytes = 0;
                // Keep the worker blocked until all the frame steps have submitted.
                for _ in 0..cycles * 30 {
                    for (index, current) in latest.iter_mut().enumerate() {
                        *current = Some(submit(index));
                        peak_jobs = peak_jobs.max(queue.pending.lock().unwrap().len());
                        peak_bytes = peak_bytes.max(bytes.load(SeqCst));
                    }
                }
                let fresh = submit(0);
                drop(latest[0].take());
                let ahead = queue.pending.lock().unwrap().len() - 1;
                println!(
                    "input={size} cycles={cycles} jobs={peak_jobs} bytes={peak_bytes} ahead={ahead}"
                );
                assert!(
                    peak_jobs <= FEATURES.len(),
                    "pending jobs exceeded source count"
                );
                assert!(
                    peak_bytes <= FEATURES.len() * INPUT_LIMIT,
                    "pending markup exceeded source caps"
                );
                assert!(
                    ahead < FEATURES.len(),
                    "fresh job queued behind too many sources"
                );

                release.send(()).unwrap();
                assert_eq!(futures::executor::block_on(blocker), Some(()));
                for _ in 0..=ahead {
                    queue.take()();
                }
                assert_eq!(*order.lock().unwrap(), [1, 2, 0]);
                assert_eq!(fresh.now_or_never(), Some(Some(())));
                assert!(queue.pending.lock().unwrap().is_empty());
                assert_eq!(bytes.load(SeqCst), 0);
            }
        }
    }

    #[test]
    fn queued_hover_markup_bounds_language_and_multipart_allocations() {
        let hover = vec![Markup {
            kind: MarkupKind::Code("x".repeat(100_000)),
            text: "x".into(),
        }];
        let prepared = prepare(hover.clone(), &mut { INPUT_LIMIT }, &mut { LINE_LIMIT });
        let bytes = retained_capacity(&prepared);
        assert!(
            bytes <= INPUT_LIMIT,
            "one marked hover retained {bytes} bytes"
        );
        let document = futures::executor::block_on(Caller::current().hover(hover));
        assert_eq!(text(&document.blocks), "x");

        let mut oversized_capacity = String::with_capacity(100_000);
        oversized_capacity.push_str("ts");
        let short = Markup {
            kind: MarkupKind::Code(oversized_capacity),
            text: "y".into(),
        };
        let mut input = INPUT_LIMIT;
        let mut lines = LINE_LIMIT;
        let first = prepare(vec![short], &mut input, &mut lines);
        let second = prepare(
            vec![
                Markup {
                    kind: MarkupKind::PlainText,
                    text: "z".into()
                };
                INPUT_LIMIT
            ],
            &mut input,
            &mut lines,
        );
        let bytes = retained_capacity(&first) + retained_capacity(&second);
        assert!(
            bytes <= INPUT_LIMIT,
            "multipart markup retained {bytes} bytes"
        );
        assert_eq!(first.markup.parts()[0].kind, MarkupKind::Code("ts".into()));
        assert!(second.truncated);
    }

    #[test]
    fn canceled_pending_jobs_are_dropped_without_running() {
        use futures::FutureExt;

        let queue = Arc::new(Queue::default());
        let bytes = Arc::new(AtomicUsize::new(0));
        let source = (Caller::current(), Feature::Hover);
        let submit = || {
            queue.submit(source, || {
                assert_eq!(
                    bytes.load(SeqCst),
                    0,
                    "replacement must drop before preparing"
                );
                let retained = RetainedInput::new(100_000, bytes.clone());
                move || {
                    let _retained = retained;
                    panic!("a canceled job ran")
                }
            })
        };
        let previous = submit();
        assert_eq!(bytes.load(SeqCst), INPUT_LIMIT);
        let current = submit();
        assert_eq!(previous.now_or_never(), Some(None::<()>));
        assert_eq!(bytes.load(SeqCst), INPUT_LIMIT);
        drop(current);
        assert!(queue.pending.lock().unwrap().is_empty());
        assert_eq!(bytes.load(SeqCst), 0);
    }

    #[test]
    fn a_started_job_runs_to_its_end_when_its_caller_cancels() {
        let queue = Arc::new(Queue::default());
        let (entered, started) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let (complete, completed) = mpsc::channel();
        let running = queue.submit((Caller::current(), Feature::Hover), || {
            move || {
                entered.send(()).unwrap();
                gate.recv().unwrap();
                complete.send(()).unwrap();
            }
        });
        spawn_parser(queue.take());
        started.recv_timeout(WAIT).unwrap();
        drop(running);
        release.send(()).unwrap();
        completed.recv_timeout(WAIT).unwrap();
    }

    #[test]
    fn bounded_signature_input_keeps_rendered_documents_and_truncation() {
        let markdown = |text| Markup {
            kind: MarkupKind::Markdown,
            text,
        };
        let plain = |text| Markup {
            kind: MarkupKind::PlainText,
            text,
        };
        let caller = Caller::current();
        for [parameter, documentation] in [
            [
                markdown("# a\r\n".repeat(LINE_LIMIT + 1)),
                plain("signature".into()),
            ],
            [
                plain("a".repeat(INPUT_LIMIT - 1) + "ế"),
                markdown("a\nsecond".into()),
            ],
            [plain("a".repeat(INPUT_LIMIT)), markdown("signature".into())],
        ] {
            let mut caps = Caps {
                input_left: INPUT_LIMIT,
                lines_left: LINE_LIMIT,
                markers_left: MARKER_LIMIT,
            };
            let expected = [
                parse_here(std::slice::from_ref(&parameter), &mut caps),
                parse_here(std::slice::from_ref(&documentation), &mut caps),
            ];
            assert_eq!(
                futures::executor::block_on(caller.signature(Some(parameter), Some(documentation))),
                expected
            );
        }
    }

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
    fn fence_tags_match_syntax_languages_and_extensions() {
        for (tag, code) in [
            ("rust", "fn main() { let value = 42; }"),
            ("rs", "fn main() { let value = 42; }"),
            ("python", "def main(): return True"),
            ("py", "def main(): return True"),
            ("toml", "port = 80"),
            ("yaml", "enabled: true"),
            ("yml", "enabled: true"),
            ("css", "main { color: red; }"),
            ("html", "<main class=\"content\"></main>"),
            ("brainfuck", "++[>++<-]"),
        ] {
            let mut doc = document(&format!("```{tag}\n{code}\n```"));
            color_code_blocks(&mut doc);
            let [Block::Code { spans, .. }] = doc.blocks.as_slice() else {
                panic!("expected a code block for {tag}");
            };
            assert_eq!(spans.is_empty(), tag == "brainfuck", "{tag}");
        }
    }

    #[test]
    fn a_newer_agent_tail_replaces_a_queued_parse() {
        use futures::executor::block_on;

        let (release, wait) = mpsc::channel();
        let hold = on_parse_thread(move || wait.recv().unwrap());
        let stale = parse_agent_tail(0, "stale".into());
        let latest = parse_agent_tail(0, "latest".into());
        release.send(()).unwrap();
        assert_eq!(block_on(hold), Some(()));
        assert_eq!(block_on(stale), None);
        assert_eq!(block_on(latest), Some(document("latest")));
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
        let (send, answer) = futures::channel::oneshot::channel();
        spawn_parser(move || {
            let start = cpu_time();
            let result = job();
            let _ = send.send((result, cpu_time() - start));
        });
        futures::executor::block_on(answer).expect("the markdown thread finished the parse")
    }

    fn cpu_time() -> Duration {
        let mut now = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `now` is a valid, writable timespec.
        let status = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut now) };
        assert_eq!(status, 0);
        Duration::new(now.tv_sec as u64, now.tv_nsec as u32)
    }

    thread_local! {
        static CPU_REPORTER: std::cell::RefCell<Option<mpsc::Sender<Duration>>> = const { std::cell::RefCell::new(None) };
    }

    pub(super) struct JobCpuTimer(Option<(Duration, mpsc::Sender<Duration>)>);

    impl JobCpuTimer {
        pub(super) fn start() -> Self {
            Self(
                CPU_REPORTER.with_borrow(|sender| {
                    sender.as_ref().map(|sender| (cpu_time(), sender.clone()))
                }),
            )
        }
    }

    impl Drop for JobCpuTimer {
        fn drop(&mut self) {
            if let Some((started, sender)) = self.0.take() {
                let _ = sender.send(cpu_time() - started);
            }
        }
    }

    #[test]
    #[ignore = "characterizes thread CPU in an optimized build"]
    fn characterize_markdown_job_cpu() {
        const ROUTE: &str = "TEMPEST_MARKDOWN_CPU_ROUTE";
        const TEST: &str = "state::markdown::tests::characterize_markdown_job_cpu";
        const PATHS: [(&str, Feature); 3] = [
            ("hover", Feature::Hover),
            ("signature", Feature::Signature),
            ("completion", Feature::Completion),
        ];

        assert!(!cfg!(debug_assertions), "run this test with --release");
        if let Ok(route) = std::env::var(ROUTE) {
            let (_, feature) = PATHS.into_iter().find(|(name, _)| *name == route).unwrap();
            characterize_route(&route, feature);
            return;
        }
        // Run each caller's first workload in a fresh process, using this test executable.
        let mut failed = Vec::new();
        for (route, _) in PATHS {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([TEST, "--exact", "--ignored", "--nocapture"])
                .env(ROUTE, route)
                .status()
                .unwrap();
            if !status.success() {
                failed.push(route);
            }
        }
        assert!(
            failed.is_empty(),
            "markdown CPU characterization failed for {failed:?}"
        );
    }

    fn cpu_workloads() -> impl Iterator<Item = (String, String, Option<usize>)> {
        let fence_count = LINE_LIMIT / 4;
        let many = "```ts\nconst value: number = 42;\n```\n\n".repeat(fence_count);
        let languages = [
            ("ts", "const value: number = 42;\n"),
            ("typescript", "const value: number = 42;\n"),
            (
                "tsx",
                "const view: JSX.Element = <div data-value={42} />;\n",
            ),
            ("js", "const value = {answer: 42};\n"),
            ("javascript", "const value = {answer: 42};\n"),
            ("jsx", "const view = <div data-value={42} />;\n"),
            ("json", "{\"answer\": 42, \"label\": \"value\"},\n"),
        ];
        let coded = languages.map(|(language, line)| {
            let repeats = ((INPUT_LIMIT - 128) / line.len()).min(LINE_LIMIT - 4);
            let body = if language == "json" {
                format!("[\n{}{{}}\n]\n", line.repeat(repeats))
            } else {
                line.repeat(repeats)
            };
            (
                language.to_owned(),
                format!("```{language}\n{body}```\n"),
                Some(1),
            )
        });
        let mixed = "```ts\nconst value = 42;\n```\n\n> ```json\n> [1, 2]\n> ```\n\n- ```typescript\n  const f = (n: number) => n + 1;\n  ```\n";
        std::iter::once(("many TypeScript fences".into(), many, Some(fence_count)))
            .chain(coded)
            .chain([("mixed and nested fences".into(), mixed.into(), None)])
            .chain(
                worst_cases(INPUT_LIMIT)
                    .into_iter()
                    .map(|(name, source)| (name, source, None)),
            )
    }

    fn signature_parameter() -> Markup {
        Markup {
            kind: MarkupKind::Code("ts".into()),
            text: "const n: number = 1;".into(),
        }
    }

    fn characterize_route(route: &str, feature: Feature) {
        use futures::executor::block_on;

        let (send, samples) = mpsc::channel();
        block_on(on_parse_thread(|| CPU_REPORTER.replace(Some(send)))).unwrap();
        let caller = Caller::current();
        let mut overruns = Vec::new();
        for (case_index, (name, source, expected_colors)) in cpu_workloads().enumerate() {
            for repetition in 0..2 {
                let size = source.len();
                let markup = Markup {
                    kind: MarkupKind::Markdown,
                    text: source.clone(),
                };
                let parameter = signature_parameter();
                let started = cpu_time();
                let (mut documents, prep) = match feature {
                    Feature::Hover => {
                        let response = caller.hover(vec![markup]);
                        let prep = cpu_time() - started;
                        (vec![block_on(response)], prep)
                    }
                    Feature::Signature => {
                        let response = caller.signature(Some(parameter), Some(markup));
                        let prep = cpu_time() - started;
                        (Vec::from(block_on(response)), prep)
                    }
                    Feature::Completion => {
                        let response = caller.completion(vec![markup]);
                        let prep = cpu_time() - started;
                        (vec![block_on(response)], prep)
                    }
                    Feature::AgentTail(_) | Feature::Test => unreachable!(),
                };
                let job = samples
                    .recv_timeout(WAIT)
                    .expect("production markdown job did not report CPU");
                let color = if feature != Feature::Completion {
                    let before = cpu_time();
                    color_code_documents(&mut documents);
                    cpu_time() - before
                } else {
                    Duration::ZERO
                };
                let total = prep + job + color;
                let colored = documents
                    .last()
                    .unwrap()
                    .blocks
                    .iter()
                    .filter(|block| matches!(block, Block::Code { spans, .. } if !spans.is_empty()))
                    .count();
                let temperature = if case_index == 0 && repetition == 0 {
                    "cold"
                } else {
                    "warm"
                };
                let ms = |time: Duration| time.as_secs_f64() * 1000.;
                println!(
                    "{route} {temperature} {name}: bytes={size} colored={colored} prep_ms={:.3} job_ms={:.3} color_ms={:.3} total_ms={:.3}",
                    ms(prep),
                    ms(job),
                    ms(color),
                    ms(total)
                );
                if let Some(expected) = expected_colors {
                    assert_eq!(colored, expected, "{route} {name} colored blocks");
                }
                if total > Duration::from_millis(250) {
                    overruns.push(format!("{temperature} {name} {:.3} ms", ms(total)));
                }
            }
        }
        assert!(
            overruns.is_empty(),
            "{route} exceeded 250 ms: {}",
            overruns.join(", ")
        );
    }

    #[test]
    #[ignore = "compares the full release workload with per-fence query compilation"]
    fn code_spans_match_the_previous_per_fence_highlighter() {
        use futures::executor::block_on;

        let caller = Caller::current();
        for (name, source, _) in cpu_workloads() {
            let markup = Markup {
                kind: MarkupKind::Markdown,
                text: source,
            };
            let mut hover = block_on(caller.hover(vec![markup.clone()]));
            let mut expected = hover.clone();
            color_without_reusing_highlighters(&mut expected);
            color_code_blocks(&mut hover);
            assert!(hover == expected, "hover {name} rendered spans differ");
            let completion = block_on(caller.completion(vec![markup.clone()]));
            assert!(
                completion == expected,
                "completion {name} rendered spans differ"
            );

            let mut signature =
                block_on(caller.signature(Some(signature_parameter()), Some(markup)));
            let mut expected = signature.clone();
            for document in &mut expected {
                color_without_reusing_highlighters(document);
            }
            color_code_documents(&mut signature);
            assert!(
                signature == expected,
                "signature {name} rendered spans differ"
            );
        }
    }
    fn color_without_reusing_highlighters(document: &mut Document) {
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

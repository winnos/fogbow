//! Single-file component boundaries and document-coordinate syntax for embedded blocks.

use std::{collections::HashMap, ops::Range, sync::Arc};

use tempest_text::{AppliedTransaction, Buffer};
use tree_sitter::{InputEdit, Parser, Point, Range as IncludedRange, Tree};

use crate::{Highlighter, Span, Token, language_for_path, parse::parse_buffer};

const BLOCK_LIMIT: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flavour {
    Vue,
    Svelte,
}

impl Flavour {
    pub fn for_language(id: &str) -> Option<Self> {
        match id {
            "vue" => Some(Self::Vue),
            "svelte" => Some(Self::Svelte),
            _ => None,
        }
    }

    fn delimiter(self) -> &'static str {
        match self {
            Self::Vue => "{{",
            Self::Svelte => "{",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Template,
    Markup,
    Script,
    Style,
    Custom,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Attributes {
    pub setup: bool,
    pub scoped: bool,
    pub module: Option<String>,
    pub context: Option<String>,
    pub src: Option<String>,
    pub lang: Option<String>,
    pub script_type: Option<String>,
}

impl Attributes {
    fn set(&mut self, name: &str, value: &str) {
        match name {
            "setup" => self.setup = true,
            "scoped" => self.scoped = true,
            "module" => self.module = Some(value.to_owned()),
            "context" => self.context = Some(value.to_owned()),
            "src" => self.src = Some(value.to_owned()),
            "lang" => self.lang = Some(value.to_owned()),
            "type" => self.script_type = Some(value.to_owned()),
            _ => (),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub kind: Kind,
    pub name: String,
    pub tag: Range<usize>,
    pub content: Range<usize>,
    pub attributes: Attributes,
    pub language: Option<&'static str>,
}

pub struct Blocks {
    map: Arc<[Block]>,
    parsed: HashMap<(usize, usize, &'static str), Subtree>,
    delimiters: Vec<Span>,
    #[cfg(feature = "test-support")]
    full_parses: usize,
    flavour: Flavour,
}

impl Blocks {
    pub fn map(&self) -> Arc<[Block]> {
        Arc::clone(&self.map)
    }

    /// Apply each transaction to every tree, including trees after the edit. Shifted
    /// included ranges are the keys used to match the old trees to the new block map.
    pub fn reparse(
        &mut self,
        html: &Tree,
        buffer: &Buffer,
        flavour: Flavour,
        edits: &[AppliedTransaction],
    ) {
        if edits.is_empty() {
            return;
        }
        let mut previous = HashMap::with_capacity(self.parsed.len());
        for ((_, _, language), mut subtree) in self.parsed.drain() {
            for edit in edits.iter().flat_map(|record| &record.edits) {
                let range = subtree.tree.included_ranges()[0];
                subtree.changed |= edit.old_range.start <= range.end_byte
                    && edit.old_range.end >= range.start_byte;
                subtree.tree.edit(&InputEdit {
                    start_byte: edit.old_range.start,
                    old_end_byte: edit.old_range.end,
                    new_end_byte: edit.new_range.end,
                    start_position: Point::new(edit.start_position.row, edit.start_position.column),
                    old_end_position: Point::new(
                        edit.old_end_position.row,
                        edit.old_end_position.column,
                    ),
                    new_end_position: Point::new(
                        edit.new_end_position.row,
                        edit.new_end_position.column,
                    ),
                });
            }
            let range = subtree.tree.included_ranges()[0];
            previous.insert((range.start_byte, range.end_byte, language), subtree);
        }
        let (map, delimiters) = scan(html, buffer, flavour);
        self.map = map.into();
        self.flavour = flavour;
        self.delimiters = delimiters;
        self.parse_blocks(buffer, previous);
    }

    fn parse_blocks(
        &mut self,
        buffer: &Buffer,
        mut previous: HashMap<(usize, usize, &'static str), Subtree>,
    ) {
        for block in self.map.iter() {
            let Some(language) = block.language else {
                continue;
            };
            if block.content.is_empty() || block.content.len() > BLOCK_LIMIT {
                continue;
            }
            let key = (block.content.start, block.content.end, language);
            let subtree = if let Some(mut subtree) = previous.remove(&key) {
                if subtree.changed {
                    set_range(&mut subtree.parser, buffer, &block.content);
                    subtree.tree = parse_buffer(&mut subtree.parser, buffer, Some(&subtree.tree));
                    subtree.changed = false;
                }
                subtree
            } else {
                #[cfg(feature = "test-support")]
                {
                    self.full_parses += 1;
                }
                Subtree::new(language, buffer, &block.content)
            };
            self.parsed.insert(key, subtree);
        }
    }

    #[cfg(feature = "test-support")]
    pub fn full_parses(&self) -> usize {
        self.full_parses
    }

    /// Replace primary HTML spans in block bodies and overlay template delimiters.
    pub fn highlights(
        &mut self,
        buffer: &Buffer,
        ranges: &[Range<usize>],
        html_spans: Vec<Span>,
    ) -> Vec<Span> {
        let masks: Vec<_> = self
            .map
            .iter()
            .map(|block| block.content.clone())
            .filter(|range| !range.is_empty())
            .collect();
        let mut spans = subtract(html_spans, &masks);
        for block in self.map.iter() {
            let Some(language) = block.language else {
                continue;
            };
            let Some(subtree) =
                self.parsed
                    .get_mut(&(block.content.start, block.content.end, language))
            else {
                continue;
            };
            for visible in ranges {
                let visible =
                    visible.start.max(block.content.start)..visible.end.min(block.content.end);
                if !visible.is_empty() {
                    spans.extend(subtree.highlighter.spans(&subtree.tree, buffer, visible));
                }
            }
        }
        spans.sort_unstable_by_key(|span| span.range.start);
        let overlays: Vec<_> = self
            .delimiters
            .iter()
            .flat_map(|span| {
                ranges.iter().filter_map(|visible| {
                    let range =
                        visible.start.max(span.range.start)..visible.end.min(span.range.end);
                    (!range.is_empty()).then_some(Span {
                        range,
                        token: span.token,
                    })
                })
            })
            .collect();
        let masks: Vec<_> = overlays.iter().map(|span| span.range.clone()).collect();
        let mut spans = subtract(spans, &masks);
        spans.extend(overlays);
        spans.sort_unstable_by_key(|span| span.range.start);
        spans
    }
}

/// Only the scanner determines boundaries. The HTML tree supplies attributes
/// where its tag agrees with the scanner, even if its parent structure differs.
pub fn split(html: &Tree, buffer: &Buffer, flavour: Flavour) -> Blocks {
    let (map, delimiters) = scan(html, buffer, flavour);
    let mut blocks = Blocks {
        map: map.into(),
        parsed: HashMap::new(),
        delimiters,
        #[cfg(feature = "test-support")]
        full_parses: 0,
        flavour,
    };
    blocks.parse_blocks(buffer, HashMap::new());
    blocks
}

struct Subtree {
    parser: Parser,
    tree: Tree,
    highlighter: Highlighter,
    changed: bool,
}

impl Subtree {
    fn new(language: &str, buffer: &Buffer, content: &Range<usize>) -> Self {
        let config =
            language_for_path(format!("block.{language}")).expect("SFC grammar is registered");
        let mut parser = Parser::new();
        parser
            .set_language(&config.grammar)
            .expect("registered grammar");
        set_range(&mut parser, buffer, content);
        Self {
            tree: parse_buffer(&mut parser, buffer, None),
            highlighter: Highlighter::new(config).expect("registered query"),
            parser,
            changed: false,
        }
    }
}

fn set_range(parser: &mut Parser, buffer: &Buffer, content: &Range<usize>) {
    let point = |offset| {
        let p = buffer.byte_to_utf8_position(offset);
        Point::new(p.row, p.column)
    };
    parser
        .set_included_ranges(&[IncludedRange {
            start_byte: content.start,
            end_byte: content.end,
            start_point: point(content.start),
            end_point: point(content.end),
        }])
        .expect("one ordered SFC range");
}

fn subtract(spans: Vec<Span>, masks: &[Range<usize>]) -> Vec<Span> {
    let mut result = Vec::with_capacity(spans.len());
    let mut first = 0;
    for span in spans {
        let mut start = span.range.start;
        while masks.get(first).is_some_and(|mask| mask.end <= start) {
            first += 1;
        }
        for mask in &masks[first..] {
            if mask.start >= span.range.end {
                break;
            }
            if start < mask.start {
                result.push(Span {
                    range: start..mask.start,
                    token: span.token,
                });
            }
            start = start.max(mask.end);
        }
        if start < span.range.end {
            result.push(Span {
                range: start..span.range.end,
                token: span.token,
            });
        }
    }
    result
}

fn scan(html: &Tree, buffer: &Buffer, flavour: Flavour) -> (Vec<Block>, Vec<Span>) {
    let text = buffer.to_string();
    let mut blocks = Vec::new();
    let mut delimiters = Vec::new();
    let mut open = Vec::new();
    let mut cursor = 0;
    let mut previous_boundary = None;
    let mut markup_start = 0;
    while let Some(tag) = next_tag(&text, &mut cursor, flavour, |comment| {
        if open.is_empty()
            && (at_boundary(&text, comment.start, previous_boundary)
                || text[comment.clone()].contains('\n'))
        {
            previous_boundary = Some(comment.end);
        }
    }) {
        if tag.closing {
            if let Some(index) = open
                .iter()
                .rposition(|name: &&str| name.eq_ignore_ascii_case(tag.name))
            {
                open.truncate(index);
                if open.is_empty() {
                    previous_boundary = Some(tag.end);
                }
            }
            continue;
        }
        let boundary = open.is_empty() && at_boundary(&text, tag.start, previous_boundary);
        let kind = match tag.name.to_ascii_lowercase().as_str() {
            "script" => Some(Kind::Script),
            "style" => Some(Kind::Style),
            "template" if flavour == Flavour::Vue => Some(Kind::Template),
            _ if flavour == Flavour::Vue => Some(Kind::Custom),
            _ => None,
        };
        if let Some(kind) = kind.filter(|_| boundary) {
            if flavour == Flavour::Svelte && markup_start < tag.start {
                blocks.push(markup(markup_start..tag.start));
            }
            let attributes = attributes(html, &text, tag, flavour);
            let language = grammar(kind, &attributes, flavour);
            let close = if tag.self_closing {
                None
            } else if kind == Kind::Template && language == Some("html") {
                template_close(&text, tag.end, tag.name, flavour)
            } else {
                raw_close(&text, tag.end, tag.name, flavour)
            };
            let content_end = if tag.self_closing {
                tag.end
            } else {
                close.map_or(text.len(), |tag| tag.start)
            };
            cursor = close.map_or(content_end, |tag| tag.end);
            previous_boundary = Some(cursor);
            markup_start = cursor;
            blocks.push(Block {
                kind,
                name: tag.name.to_owned(),
                tag: tag.start..tag.end,
                content: tag.end..content_end,
                language,
                attributes,
            });
        } else if !tag.self_closing && !crate::html_tags::is_void(tag.name) {
            if tag.name.eq_ignore_ascii_case("script") || tag.name.eq_ignore_ascii_case("style") {
                cursor =
                    raw_close(&text, tag.end, tag.name, flavour).map_or(text.len(), |tag| tag.end);
            } else {
                open.push(tag.name);
            }
        }
    }
    if flavour == Flavour::Svelte && markup_start < text.len() {
        blocks.push(markup(markup_start..text.len()));
    }
    for block in &blocks {
        if block.language == Some("html") && block.content.len() <= BLOCK_LIMIT {
            collect_delimiters(&text, &block.content, flavour, &mut delimiters);
        }
    }
    (blocks, delimiters)
}

fn at_boundary(text: &str, start: usize, previous: Option<usize>) -> bool {
    let line_start = text[..start].rfind('\n').map_or(0, |index| index + 1);
    let boundary = line_start.max(previous.unwrap_or_default());
    text[boundary..start].trim().is_empty()
}

fn markup(content: Range<usize>) -> Block {
    Block {
        kind: Kind::Markup,
        name: String::new(),
        tag: content.start..content.start,
        content,
        language: Some("html"),
        attributes: Attributes::default(),
    }
}

fn grammar(kind: Kind, attrs: &Attributes, flavour: Flavour) -> Option<&'static str> {
    if attrs.src.is_some() {
        return None;
    }
    match (kind, attrs.lang.as_deref()) {
        (Kind::Template | Kind::Markup, None | Some("html")) => Some("html"),
        (Kind::Script, Some("ts")) => Some("ts"),
        (Kind::Script, Some("tsx")) => Some("tsx"),
        (Kind::Script, Some("jsx")) => Some("jsx"),
        (Kind::Script, None)
            if flavour == Flavour::Svelte
                && attrs.script_type.as_deref() == Some("text/typescript") =>
        {
            Some("ts")
        }
        (Kind::Script, None | Some("js")) => Some("js"),
        (Kind::Style, Some("scss")) => Some("scss"),
        (Kind::Style, Some("less")) => Some("less"),
        (Kind::Style, None | Some("css" | "postcss")) => Some("css"),
        _ => None,
    }
}

#[derive(Clone, Copy)]
struct Tag<'a> {
    name: &'a str,
    start: usize,
    name_end: usize,
    end: usize,
    closing: bool,
    self_closing: bool,
}

fn tag_at(text: &str, start: usize, flavour: Flavour) -> Option<Tag<'_>> {
    let bytes = text.as_bytes();
    let closing = bytes.get(start + 1) == Some(&b'/');
    let name_start = start + 1 + usize::from(closing);
    if !bytes.get(name_start)?.is_ascii_alphabetic() {
        return None;
    }
    let mut name_end = name_start + 1;
    while bytes
        .get(name_end)
        .is_some_and(|byte| byte.is_ascii_alphanumeric() || b"-_.:".contains(byte))
    {
        name_end += 1;
    }
    if !bytes
        .get(name_end)
        .is_some_and(|byte| byte.is_ascii_whitespace() || b"/>".contains(byte))
    {
        return None;
    }
    let mut index = name_end;
    while let Some(&byte) = bytes.get(index) {
        index = match byte {
            b'>' => {
                return Some(Tag {
                    name: &text[name_start..name_end],
                    start,
                    name_end,
                    end: index + 1,
                    closing,
                    self_closing: bytes[index - 1] == b'/',
                });
            }
            b'\'' | b'"' => quoted_end(bytes, index, false)?,
            b'{' if flavour == Flavour::Svelte => expression_end(text, index, flavour)?,
            b'<' => return None,
            _ => index + 1,
        };
    }
    None
}

fn next_tag<'a>(
    text: &'a str,
    cursor: &mut usize,
    flavour: Flavour,
    mut comment: impl FnMut(Range<usize>),
) -> Option<Tag<'a>> {
    let bytes = text.as_bytes();
    while let Some(&byte) = bytes.get(*cursor) {
        let start = *cursor;
        *cursor += 1;
        match byte {
            b'<' if text[start..].starts_with("<!--") => {
                *cursor = text[start + 4..]
                    .find("-->")
                    .map_or(text.len(), |end| start + 7 + end);
                comment(start..*cursor);
            }
            b'<' => {
                if let Some(tag) = tag_at(text, start, flavour) {
                    *cursor = tag.end;
                    return Some(tag);
                }
            }
            b'{' if text[start..].starts_with(flavour.delimiter()) => {
                if let Some(end) = expression_end(text, start, flavour) {
                    *cursor = end;
                }
            }
            _ => (),
        }
    }
    None
}

fn raw_close<'a>(text: &'a str, start: usize, name: &str, flavour: Flavour) -> Option<Tag<'a>> {
    text[start..].match_indices("</").find_map(|(offset, _)| {
        let tag = tag_at(text, start + offset, flavour)?;
        tag.name.eq_ignore_ascii_case(name).then_some(tag)
    })
}

fn template_close<'a>(
    text: &'a str,
    mut cursor: usize,
    name: &str,
    flavour: Flavour,
) -> Option<Tag<'a>> {
    let mut depth = 1;
    while let Some(tag) = next_tag(text, &mut cursor, flavour, |_| {}) {
        if tag.name.eq_ignore_ascii_case(name) {
            if tag.closing {
                depth -= 1;
                if depth == 0 {
                    return Some(tag);
                }
            } else if !tag.self_closing {
                depth += 1;
            }
        } else if !tag.closing
            && !tag.self_closing
            && (tag.name.eq_ignore_ascii_case("script") || tag.name.eq_ignore_ascii_case("style"))
        {
            cursor = raw_close(text, tag.end, tag.name, flavour)?.end;
        }
    }
    None
}

fn attributes(tree: &Tree, text: &str, tag: Tag<'_>, flavour: Flavour) -> Attributes {
    let mut result = Attributes::default();
    if let Some(node) = tree
        .root_node()
        .descendant_for_byte_range(tag.start, tag.end)
        && node.byte_range() == (tag.start..tag.end)
        && matches!(node.kind(), "start_tag" | "self_closing_tag")
        && !node.has_error()
    {
        let mut cursor = node.walk();
        for attr in node
            .named_children(&mut cursor)
            .filter(|child| child.kind() == "attribute")
        {
            let mut cursor = attr.walk();
            let mut nodes = attr.named_children(&mut cursor);
            if let Some(name) = nodes.next() {
                let value = nodes.next().map_or("", |node| {
                    let value = &text[node.byte_range()];
                    if node.kind() == "quoted_attribute_value" {
                        &value[1..value.len() - 1]
                    } else {
                        value
                    }
                });
                result.set(&text[name.byte_range()].to_ascii_lowercase(), value);
            }
        }
    } else {
        visit_attributes(text, tag, flavour, |name, value, _| {
            result.set(&name.to_ascii_lowercase(), &text[value]);
        });
    }
    result
}

fn visit_attributes(
    text: &str,
    tag: Tag<'_>,
    flavour: Flavour,
    mut visit: impl FnMut(&str, Range<usize>, bool),
) {
    let bytes = text.as_bytes();
    let end = tag.end - 1 - usize::from(tag.self_closing);
    let mut cursor = tag.name_end;
    while cursor < end {
        if bytes[cursor].is_ascii_whitespace() || bytes[cursor] == b'=' {
            cursor += 1;
            continue;
        }
        if flavour == Flavour::Svelte && bytes[cursor] == b'{' {
            cursor = expression_end(text, cursor, flavour).unwrap_or(end);
            continue;
        }
        let start = cursor;
        while cursor < end && !bytes[cursor].is_ascii_whitespace() && bytes[cursor] != b'=' {
            cursor += 1;
        }
        let name = &text[start..cursor];
        while cursor < end && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if cursor == end || bytes[cursor] != b'=' {
            visit(name, cursor..cursor, false);
            continue;
        }
        cursor += 1;
        while cursor < end && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        let start = cursor;
        let quoted = matches!(bytes[cursor], b'\'' | b'"');
        if quoted {
            cursor = quoted_end(bytes, cursor, false).unwrap_or(tag.end);
            visit(name, start + 1..cursor - 1, true);
        } else {
            if flavour == Flavour::Svelte && bytes[cursor] == b'{' {
                cursor = expression_end(text, cursor, flavour).unwrap_or(end);
            } else {
                while cursor < end && !bytes[cursor].is_ascii_whitespace() {
                    cursor += 1;
                }
            }
            visit(name, start..cursor, false);
        }
    }
}

fn quoted_end(bytes: &[u8], start: usize, escaped: bool) -> Option<usize> {
    let mut cursor = start + 1;
    while let Some(&byte) = bytes.get(cursor) {
        if byte == bytes[start] {
            return Some(cursor + 1);
        }
        cursor += if escaped && byte == b'\\' { 2 } else { 1 };
    }
    None
}

fn expression_end(text: &str, start: usize, flavour: Flavour) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut cursor = start + flavour.delimiter().len();
    let mut depth = 0;
    while let Some(&byte) = bytes.get(cursor) {
        match byte {
            b'}' if depth == 0 => {
                return if flavour == Flavour::Svelte {
                    Some(cursor + 1)
                } else {
                    (bytes.get(cursor + 1) == Some(&b'}')).then_some(cursor + 2)
                };
            }
            b'}' => depth -= 1,
            b'{' => depth += 1,
            b'\'' | b'"' | b'`' => {
                cursor = quoted_end(bytes, cursor, true)?;
                continue;
            }
            b'/' if bytes.get(cursor + 1) == Some(&b'*') => {
                cursor += text[cursor..].find("*/")? + 2;
                continue;
            }
            b'/' if bytes.get(cursor + 1) == Some(&b'/') => {
                cursor += text[cursor..].find('\n')?;
                continue;
            }
            _ => (),
        }
        cursor += 1;
    }
    None
}

fn collect_delimiters(text: &str, range: &Range<usize>, flavour: Flavour, spans: &mut Vec<Span>) {
    let text = &text[..range.end];
    let bytes = text.as_bytes();
    let mut cursor = range.start;
    while let Some(&byte) = bytes.get(cursor) {
        let start = cursor;
        cursor += 1;
        match byte {
            b'<' if text[start..].starts_with("<!--") => {
                cursor = text[start + 4..]
                    .find("-->")
                    .map_or(text.len(), |end| start + 7 + end);
            }
            b'<' => {
                if let Some(tag) = tag_at(text, start, flavour) {
                    if !tag.closing {
                        visit_attributes(text, tag, flavour, |_, value, quoted| {
                            if (quoted || flavour == Flavour::Svelte)
                                && text[value.clone()].starts_with(flavour.delimiter())
                                && expression_end(text, value.start, flavour) == Some(value.end)
                            {
                                expression_spans(text, value.start, value.end, flavour, spans);
                            }
                        });
                    }
                    cursor = tag.end;
                }
            }
            b'{' if text[start..].starts_with(flavour.delimiter()) => {
                if let Some(end) = expression_end(text, start, flavour) {
                    expression_spans(text, start, end, flavour, spans);
                    cursor = end;
                }
            }
            _ => (),
        }
    }
}

fn expression_spans(text: &str, start: usize, end: usize, flavour: Flavour, spans: &mut Vec<Span>) {
    let width = flavour.delimiter().len();
    spans.push(Span {
        range: start..start + width,
        token: Token::Embedded,
    });
    if flavour == Flavour::Svelte {
        let tail = &text[start + width..end - width];
        let keyword = tail.split_whitespace().next().unwrap_or("");
        if matches!(
            keyword,
            "#if"
                | ":else"
                | "/if"
                | "#each"
                | "/each"
                | "#await"
                | ":then"
                | ":catch"
                | "/await"
                | "#key"
                | "/key"
                | "#snippet"
                | "/snippet"
                | "@html"
                | "@const"
                | "@render"
        ) {
            let offset = start + width + tail.len() - tail.trim_start().len();
            spans.push(Span {
                range: offset..offset + keyword.len(),
                token: Token::Keyword,
            });
        }
    }
    spans.push(Span {
        range: end - width..end,
        token: Token::Embedded,
    });
}

/// Build Structure rows in document coordinates using the scanner's block map.
pub fn outline(
    blocks: &Blocks,
    html: &Tree,
    buffer: &Buffer,
) -> (Vec<crate::web_symbols::Symbol>, bool) {
    use crate::{
        TreeSnapshot, top_level,
        web_symbols::{self, LIMIT, Symbol},
    };
    let source = buffer.to_string();
    let mut rows = Vec::new();
    for block in blocks.map.iter() {
        if block.kind == Kind::Markup && source[block.content.clone()].trim().is_empty() {
            continue;
        }
        if rows.len() == LIMIT {
            return (rows, true);
        }
        let selection = if block.tag.is_empty() {
            block.tag.clone()
        } else {
            let start = block.tag.start + 1;
            start..start + block.name.len()
        };
        rows.push(Symbol {
            name: outline_label(block, blocks.flavour),
            kind: web_symbols::Kind::Element,
            range: block.tag.start..block.content.end.max(block.tag.end),
            selection,
            depth: 0,
        });
        let remaining = LIMIT - rows.len();
        let Some(language) = block.language else {
            continue;
        };
        let subtree = blocks
            .parsed
            .get(&(block.content.start, block.content.end, language));
        let (mut children, truncated) =
            match block.kind {
                Kind::Template | Kind::Markup => web_symbols::outline_tree(
                    subtree.map_or_else(|| html.root_node(), |subtree| subtree.tree.root_node()),
                    &source,
                    true,
                    &block.content,
                    remaining,
                ),
                Kind::Style => {
                    let Some(subtree) = subtree else { continue };
                    web_symbols::outline_tree(
                        subtree.tree.root_node(),
                        &source,
                        false,
                        &block.content,
                        remaining,
                    )
                }
                Kind::Script => {
                    let Some(subtree) = subtree else { continue };
                    let tree = TreeSnapshot(subtree.tree.clone(), Arc::default(), None);
                    let declarations = top_level::scan(&tree, buffer).declarations;
                    let truncated = declarations.len() > remaining;
                    rows.extend(declarations.into_iter().take(remaining).map(|declaration| {
                        Symbol {
                            name: declaration.name,
                            kind: web_symbols::Kind::Variable,
                            range: declaration.range,
                            selection: declaration.name_range,
                            depth: 1,
                        }
                    }));
                    if truncated {
                        return (rows, true);
                    }
                    continue;
                }
                Kind::Custom => continue,
            };
        for child in &mut children {
            child.depth = child.depth.saturating_add(1);
        }
        rows.append(&mut children);
        if truncated {
            return (rows, true);
        }
    }
    (rows, false)
}

fn outline_label(block: &Block, flavour: Flavour) -> String {
    use std::fmt::Write;
    if block.kind == Kind::Markup {
        return "markup".into();
    }
    let mut name = block.name.clone();
    if block.attributes.setup {
        name.push_str(" setup");
    }
    if block.attributes.scoped {
        name.push_str(" scoped");
    }
    if block.attributes.module.is_some() || block.attributes.context.as_deref() == Some("module") {
        name.push_str(" module");
    }
    let language = match block.kind {
        Kind::Script if flavour == Flavour::Vue => {
            block.attributes.lang.as_deref().or(block.language)
        }
        Kind::Style => block.attributes.lang.as_deref(),
        _ => None,
    };
    if let Some(language) = language {
        write!(name, " ({language})").unwrap();
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SyntaxState;

    fn assert_block_content(source: &str, flavour: Flavour, kind: Kind, expected: &str) {
        let buffer = Buffer::new(source);
        let html = SyntaxState::new(language_for_path("fixture.html").unwrap(), &buffer).unwrap();
        let blocks = split(html.tree(), &buffer, flavour).map();
        let block = blocks.iter().find(|block| block.kind == kind).unwrap();
        assert_eq!(&source[block.content.clone()], expected);
    }

    #[test]
    fn a_vue_template_after_a_same_line_comment_is_a_top_level_block() {
        assert_block_content(
            include_str!("../../../fixtures/vue-sample/src/CommentThenTemplate.vue"),
            Flavour::Vue,
            Kind::Template,
            "<p>Hello</p>",
        );
    }

    #[test]
    fn a_svelte_script_after_a_same_line_comment_is_a_top_level_block() {
        assert_block_content(
            include_str!("../../../fixtures/svelte-sample/src/lib/CommentThenScript.svelte"),
            Flavour::Svelte,
            Kind::Script,
            "const count: number = 1;",
        );
    }
}

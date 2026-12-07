use std::iter::once;

use crate::parse::{Element, Kind, Node, numbering, unexpected};
use crate::snippet::{Builder, too_large};
use crate::{EmmetError, MAX_EXPANSION_BYTES, Options, Syntax};

#[derive(Clone, Copy)]
struct Repeat {
    index: usize,
    count: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Placement {
    Root,
    Inline,
    Block,
}

#[derive(Clone, Copy)]
struct Context {
    repeat: Repeat,
    implicit: &'static str,
    depth: usize,
    placement: Placement,
}

enum Task {
    Visit(usize, usize, Context),
    Close(String, Context, usize),
}

// Group wrappers are transparent to layout. Summarizing them once also lets the
// renderer skip any number of repetitions of a group containing only empty text.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Layout {
    Empty,
    Inline,
    Implicit,
    Block,
}

pub(crate) fn render(
    nodes: &[Node<'_>],
    options: &Options<'_>,
    output: &mut Builder,
) -> Result<(), EmmetError> {
    let mut layouts = vec![Layout::Empty; nodes.len()];
    for (id, node) in nodes.iter().enumerate().rev() {
        layouts[id] = match &node.kind {
            Kind::Group => children_layout(node, &layouts),
            Kind::Text("") => Layout::Empty,
            Kind::Text(_) => Layout::Inline,
            Kind::Element(element) if element.name.is_empty() => Layout::Implicit,
            Kind::Element(element) if inline(element.name) => Layout::Inline,
            Kind::Element(_) => Layout::Block,
        };
    }

    let root = Context {
        repeat: Repeat { index: 0, count: 1 },
        implicit: "div",
        depth: 0,
        placement: Placement::Root,
    };
    // Keeping traversal on the heap avoids recursion through user-authored nesting.
    let mut tasks = vec![Task::Visit(0, 0, root)];
    while let Some(task) = tasks.pop() {
        let (id, index, context) = match task {
            Task::Visit(id, index, context) => (id, index, context),
            Task::Close(name, children, offset) => {
                if children.placement == Placement::Block {
                    line(output, options.indent, children.depth - 1, offset)?;
                }
                output.push("</", offset)?;
                output.push(&name, offset)?;
                output.push(">", offset)?;
                continue;
            }
        };
        if layouts[id] == Layout::Empty {
            continue;
        }

        let node = &nodes[id];
        let mut current = context;
        if let Some(count) = node.count {
            if index + 1 < count {
                tasks.push(Task::Visit(id, index + 1, context));
            }
            current.repeat = Repeat { index, count };
        }
        let offset = node.offset;
        if matches!(node.kind, Kind::Group) {
            visit_children(node, current, &layouts, &mut tasks);
            continue;
        }
        match current.placement {
            Placement::Block => line(output, options.indent, current.depth, offset)?,
            Placement::Root if !output.is_empty() => output.push("\n", offset)?,
            Placement::Root | Placement::Inline => {}
        }
        match &node.kind {
            Kind::Group => unreachable!("groups are transparent"),
            Kind::Text(text) => {
                write_numbered(text, current.repeat, offset, |part| {
                    output.push(part, offset)
                })?;
            }
            Kind::Element(element) => {
                let mut name = String::new();
                let raw_name = if element.name.is_empty() {
                    current.implicit
                } else {
                    element.name
                };
                write_numbered(raw_name, current.repeat, offset, |part| {
                    if part.len() > MAX_EXPANSION_BYTES - name.len() {
                        return Err(too_large(offset));
                    }
                    name.push_str(part);
                    Ok(())
                })?;
                output.push("<", offset)?;
                output.push(&name, offset)?;
                attributes(
                    output,
                    element,
                    &name,
                    current.repeat,
                    options.syntax,
                    offset,
                )?;

                let layout = children_layout(node, &layouts);
                if void(&name) {
                    if layout != Layout::Empty {
                        return Err(unexpected('>', nodes[node.children[0]].offset));
                    }
                    output.push(
                        if options.syntax == Syntax::Jsx {
                            " />"
                        } else {
                            ">"
                        },
                        offset,
                    )?;
                    continue;
                }
                output.push(">", offset)?;
                if layout == Layout::Empty {
                    output.tab_stop(offset)?;
                }

                let implicit = implicit_child(&name);
                let block =
                    layout == Layout::Block || layout == Layout::Implicit && !inline(implicit);
                let children = Context {
                    implicit,
                    placement: if block {
                        Placement::Block
                    } else {
                        Placement::Inline
                    },
                    depth: current.depth + 1,
                    ..current
                };
                tasks.push(Task::Close(name, children, offset));
                visit_children(node, children, &layouts, &mut tasks);
            }
        }
    }
    Ok(())
}

fn children_layout(node: &Node<'_>, layouts: &[Layout]) -> Layout {
    node.children
        .iter()
        .map(|&child| layouts[child])
        .max()
        .unwrap_or(Layout::Empty)
}

fn visit_children(node: &Node<'_>, context: Context, layouts: &[Layout], tasks: &mut Vec<Task>) {
    tasks.extend(
        node.children.iter().rev().filter_map(|&id| {
            (layouts[id] != Layout::Empty).then_some(Task::Visit(id, 0, context))
        }),
    );
}

fn line(output: &mut Builder, indent: &str, depth: usize, offset: usize) -> Result<(), EmmetError> {
    output.push("\n", offset)?;
    if !indent.is_empty() {
        for _ in 0..depth {
            output.push(indent, offset)?;
        }
    }
    Ok(())
}

fn attributes(
    output: &mut Builder,
    element: &Element<'_>,
    tag: &str,
    repeat: Repeat,
    syntax: Syntax,
    offset: usize,
) -> Result<(), EmmetError> {
    let explicit = |name| {
        element
            .attributes
            .iter()
            .rfind(|&&(key, _)| attribute_name(key, syntax) == name)
            .map(|&(_, value)| value)
    };
    let defaults = default_attributes(tag);
    for &(key, value) in defaults {
        let name = attribute_name(key, syntax);
        attribute(
            output,
            name,
            once(explicit(name).unwrap_or(value)),
            repeat,
            offset,
        )?;
    }
    if let Some(id) = element.id {
        attribute(
            output,
            "id",
            once(explicit("id").unwrap_or(id)),
            repeat,
            offset,
        )?;
    }
    let class = attribute_name("class", syntax);
    if !element.classes.is_empty() {
        let values = element.classes.iter().copied().chain(explicit(class));
        attribute(output, class, values, repeat, offset)?;
    }
    for &(key, value) in &element.attributes {
        let name = attribute_name(key, syntax);
        if defaults
            .iter()
            .any(|&(key, _)| attribute_name(key, syntax) == name)
            || name == "id" && element.id.is_some()
            || name == class && !element.classes.is_empty()
        {
            continue;
        }
        attribute(output, name, once(value), repeat, offset)?;
    }
    Ok(())
}

fn attribute<'a>(
    output: &mut Builder,
    name: &str,
    values: impl Iterator<Item = &'a str>,
    repeat: Repeat,
    offset: usize,
) -> Result<(), EmmetError> {
    output.push(" ", offset)?;
    output.push(name, offset)?;
    output.push("=\"", offset)?;
    let mut empty = true;
    for value in values.filter(|value| !value.is_empty()) {
        if !empty {
            output.push(" ", offset)?;
        }
        empty = false;
        write_numbered(value, repeat, offset, |part| {
            let mut pieces = part.split('"');
            output.push(pieces.next().unwrap_or_default(), offset)?;
            for piece in pieces {
                output.push("&quot;", offset)?;
                output.push(piece, offset)?;
            }
            Ok(())
        })?;
    }
    if empty {
        output.tab_stop(offset)?;
    }
    output.push("\"", offset)
}

fn write_numbered(
    mut text: &str,
    repeat: Repeat,
    offset: usize,
    mut emit: impl FnMut(&str) -> Result<(), EmmetError>,
) -> Result<(), EmmetError> {
    while let Some(mark) = text.find(['$', '\\']) {
        emit(&text[..mark])?;
        let token = &text[mark..];
        if let Some(rest) = token.strip_prefix('\\') {
            if rest.starts_with(['$', '\\', '}', '{', '"', '\'']) {
                emit(&rest[..1])?;
                text = &rest[1..];
            } else {
                emit("\\")?;
                text = rest;
            }
            continue;
        }

        let (width, modifier, rest) = numbering(token);
        let (reverse, start) = match modifier {
            Some((true, "")) => (true, 1),
            Some((reverse, digits)) => (
                reverse,
                digits
                    .parse::<usize>()
                    .map_err(|_| unexpected('@', offset))?,
            ),
            None => (false, 1),
        };
        let step = if reverse {
            repeat.count - 1 - repeat.index
        } else {
            repeat.index
        };
        let number = start as u128 + step as u128;
        if width > MAX_EXPANSION_BYTES {
            return Err(too_large(offset));
        }
        emit(&format!("{number:0width$}"))?;
        text = rest;
    }
    emit(text)
}

fn attribute_name(name: &str, syntax: Syntax) -> &str {
    match (syntax, name) {
        (Syntax::Jsx, "class") => "className",
        (Syntax::Jsx, "for") => "htmlFor",
        _ => name,
    }
}

fn default_attributes(tag: &str) -> &'static [(&'static str, &'static str)] {
    match tag {
        "a" => &[("href", "")],
        "img" => &[("src", ""), ("alt", "")],
        "link" => &[("rel", "stylesheet"), ("href", "")],
        "input" => &[("type", "text")],
        "label" => &[("for", "")],
        "form" => &[("action", "")],
        "script" | "iframe" => &[("src", "")],
        "option" => &[("value", "")],
        _ => &[],
    }
}

fn implicit_child(tag: &str) -> &'static str {
    match tag {
        "ul" | "ol" => "li",
        "table" | "tbody" | "thead" | "tfoot" => "tr",
        "tr" => "td",
        "select" | "optgroup" => "option",
        "span" | "a" | "em" | "strong" | "b" | "i" | "code" | "label" | "small" => "span",
        _ => "div",
    }
}

fn inline(tag: &str) -> bool {
    matches!(
        tag,
        "a" | "abbr"
            | "audio"
            | "b"
            | "bdi"
            | "bdo"
            | "br"
            | "button"
            | "canvas"
            | "cite"
            | "code"
            | "data"
            | "del"
            | "dfn"
            | "em"
            | "embed"
            | "i"
            | "iframe"
            | "img"
            | "input"
            | "ins"
            | "kbd"
            | "label"
            | "map"
            | "mark"
            | "meter"
            | "object"
            | "output"
            | "picture"
            | "progress"
            | "q"
            | "ruby"
            | "s"
            | "samp"
            | "select"
            | "small"
            | "span"
            | "strong"
            | "sub"
            | "sup"
            | "textarea"
            | "time"
            | "u"
            | "var"
            | "video"
            | "wbr"
    )
}

fn void(tag: &str) -> bool {
    matches!(
        tag,
        "br" | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "area"
            | "base"
            | "col"
            | "embed"
            | "source"
            | "track"
            | "wbr"
    )
}

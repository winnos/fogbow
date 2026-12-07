//! Paint parsed Markdown using the workbench typography and syntax palette.
use crate::{
    hover::{open_link, separator},
    state::{
        markdown::{Block, Document, Paragraph},
        theme::{Color, TypeStyle},
        tooltip::Content,
    },
    theme_adapter::{ThemeAdapter, color, length},
    tooltip::TooltipHost,
};
use gpui::{prelude::*, *};

#[cfg(test)]
use crate::hover::{DOCUMENT_RUNS, PARAGRAPH_RUNS, SHAPED_BYTES};

#[derive(Clone, Copy)]
pub(crate) struct Style<'a> {
    pub(crate) link_prefix: &'a str,
    pub(crate) code_prefix: &'static str,
    pub(crate) ellipsis_selector: &'static str,
    pub(crate) code_control: Option<&'a CodeControl<'a>>,
}

type CodeControl<'a> = dyn Fn(usize, &str) -> Stateful<Div> + 'a;

pub(crate) fn document(
    model: &Document,
    tooltips: &TooltipHost,
    a: &ThemeAdapter,
    style: Style<'_>,
) -> Vec<AnyElement> {
    let mut index = 0;
    let mut elements: Vec<_> = model
        .blocks
        .iter()
        .map(|block| {
            markdown_block(
                block,
                a,
                tooltips,
                style,
                &mut index,
                a.theme.color.text_primary,
            )
        })
        .collect();
    if model.truncated {
        elements.push(
            div()
                .debug_selector(move || style.ellipsis_selector.into())
                .text_color(color(a.theme.color.text_muted))
                .child("…")
                .into_any_element(),
        );
    }
    elements
}

fn markdown_block(
    block: &Block,
    a: &ThemeAdapter,
    tooltips: &TooltipHost,
    style: Style<'_>,
    index: &mut usize,
    ink: Color,
) -> AnyElement {
    let s = &a.scales;
    let c = &a.theme.color;
    match block {
        Block::Paragraph(inlines) => paragraph_text(
            tooltips,
            Paragraph::new(inlines, false, index),
            &s.typography.ui_md,
            &s.typography.ui_md_strong,
            ink,
            style.link_prefix,
            a,
        ),
        Block::Heading(level, inlines) => div()
            .mt(length(if *index == 0 {
                s.space.step_0
            } else {
                s.space.step_2
            }))
            .mb(length(s.space.step_1))
            .child(paragraph_text(
                tooltips,
                Paragraph::new(inlines, true, index),
                &s.typography.ui_md,
                &s.typography.ui_md_strong,
                if *level <= 2 {
                    c.text_primary
                } else {
                    c.text_secondary
                },
                style.link_prefix,
                a,
            ))
            .into_any_element(),
        Block::Code { text, spans, .. } => {
            let id = *index;
            *index += 1;
            let mut code = div()
                .id((style.code_prefix, id))
                .debug_selector(move || format!("{}-{id}", style.code_prefix))
                .bg(color(c.hover_code_background))
                .rounded(length(s.radius.sm))
                .py(length(s.space.step_1_5))
                .px(length(s.space.step_2))
                .min_w(length(0.))
                .max_w_full()
                .text_size(length(s.typography.code_sm.size))
                .line_height(length(s.typography.code_sm.line));
            if let Some(control) = style.code_control {
                code = code.child(div().flex().justify_end().child(control(id, text)));
            }
            for (line, offset) in text.split('\n').scan(0, |at, line| {
                let offset = *at;
                *at += line.len() + 1;
                Some((line, offset))
            }) {
                let mut runs = Vec::new();
                let font = a.font(true, &s.typography.code_sm, false);
                let mut push = |len, ink| {
                    if len > 0 {
                        runs.push(TextRun {
                            len,
                            font: font.clone(),
                            color: color(ink),
                            ..Default::default()
                        });
                    }
                };
                let end = offset + line.len();
                let mut at = offset;
                let first = spans.partition_point(|(range, _)| range.end <= offset);
                for (range, token) in &spans[first..] {
                    if range.start >= end {
                        break;
                    }
                    let start = range.start.max(at);
                    let stop = range.end.min(end);
                    push(start - at, c.text_primary);
                    push(stop - start, a.theme.syntax.color_for(token.capture()));
                    at = stop;
                }
                push(end - at, c.text_primary);
                shaped_runs(&runs);
                code = code.child(
                    div()
                        .min_h(length(s.typography.code_sm.line))
                        .min_w(length(0.))
                        .max_w_full()
                        .child(StyledText::new(line.to_owned()).with_runs(runs)),
                );
            }
            code.into_any_element()
        }
        Block::List { ordered, items } => {
            let mut list = div().flex().flex_col().gap(length(s.space.step_0_5));
            for (i, blocks) in items.iter().enumerate() {
                let mut item = div().flex().flex_col().min_w(length(0.)).flex_1();
                for block in blocks {
                    item = item.child(markdown_block(block, a, tooltips, style, index, ink));
                }
                list = list.child(
                    div()
                        .flex()
                        .child(
                            div()
                                .w(length(s.space.step_4))
                                .text_color(color(c.text_muted))
                                .child(if *ordered {
                                    format!("{}.", i + 1)
                                } else {
                                    "•".into()
                                }),
                        )
                        .child(item),
                );
            }
            list.into_any_element()
        }
        Block::Quote(blocks) => {
            let mut quote = div()
                .border_l(length(s.border.indicator))
                .border_color(color(c.border_strong))
                .pl(length(s.space.step_2))
                .text_color(color(c.text_secondary))
                .flex()
                .flex_col();
            for block in blocks {
                quote = quote.child(markdown_block(
                    block,
                    a,
                    tooltips,
                    style,
                    index,
                    c.text_secondary,
                ));
            }
            quote.into_any_element()
        }
        Block::Rule => separator(a).into_any_element(),
    }
}

/// One paragraph as one text element, so the platform text layout wraps every run.
/// Inline code keeps the code font at the paragraph's size and line height.
pub(crate) fn paragraph_text(
    tooltips: &TooltipHost,
    paragraph: Paragraph,
    regular: &TypeStyle,
    strong: &TypeStyle,
    ink: Color,
    link_prefix: &str,
    a: &ThemeAdapter,
) -> AnyElement {
    let Paragraph { text, spans, links } = paragraph;
    let link_ink = color(a.theme.color.hover_link);
    let runs: Vec<TextRun> = spans
        .iter()
        .map(|span| TextRun {
            len: span.len,
            font: if span.code {
                // Code inside bold keeps the bold weight.
                let style = if span.strong {
                    strong
                } else {
                    &a.scales.typography.code_sm
                };
                a.font(true, style, span.italic)
            } else {
                a.font(
                    false,
                    if span.strong { strong } else { regular },
                    span.italic,
                )
            },
            color: if span.link.is_some() {
                link_ink
            } else {
                color(ink)
            },
            underline: span.link.map(|_| UnderlineStyle {
                thickness: length(a.scales.border.hairline),
                color: Some(link_ink),
                wavy: false,
            }),
            ..Default::default()
        })
        .collect();
    shaped_runs(&runs);
    #[cfg(test)]
    let recorded = runs.clone();
    let styled = StyledText::new(text).with_runs(runs);
    let layout = styled.layout().clone();
    #[cfg(test)]
    PARAGRAPH_RUNS.with(|last| *last.borrow_mut() = Some((layout.clone(), recorded)));
    let element = div()
        .relative()
        .min_w(length(0.))
        .text_size(length(regular.size))
        .line_height(length(regular.line));
    let Some((first, _, _)) = links.first() else {
        return element.child(styled).into_any_element();
    };
    let id = SharedString::from(format!("{link_prefix}-text-{first}"));
    let ranges = links.iter().map(|(_, range, _)| range.clone()).collect();
    let anchors = links
        .iter()
        .map(|(id, range, url)| {
            (
                format!("{link_prefix}-{id}"),
                range.clone(),
                Content::Text(url.clone()),
            )
        })
        .collect();
    let urls: Vec<String> = links.into_iter().map(|(_, _, url)| url).collect();
    // The text records a press for any button. Only let left presses reach it,
    // and check the release before its same-link click handler runs.
    let left = std::rc::Rc::new(std::cell::Cell::new(false));
    element
        .capture_any_mouse_down(|event, _, cx| {
            if event.button != MouseButton::Left {
                cx.stop_propagation();
            }
        })
        .capture_any_mouse_up({
            let left = left.clone();
            move |event, _, _| left.set(event.button == MouseButton::Left)
        })
        .child(
            InteractiveText::new(id, styled).on_click(ranges, move |link, _, cx| {
                if left.get() {
                    open_link(&urls[link], cx)
                }
            }),
        )
        .child(tooltips.anchor_text(layout, anchors, a))
        .into_any_element()
}

fn shaped_runs(runs: &[TextRun]) {
    #[cfg(test)]
    {
        SHAPED_BYTES
            .with(|count| count.set(count.get() + runs.iter().map(|run| run.len).sum::<usize>()));
        DOCUMENT_RUNS.with(|recorded| recorded.borrow_mut().extend_from_slice(runs));
    }
    #[cfg(not(test))]
    let _ = runs;
}

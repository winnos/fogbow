use crate::{foundation::Foundation, measurement};
use gpui::Context;
use std::path::Path;

const CSS_FILE: &str = "perf/large.css";
const SCROLL_SAMPLES: usize = 300;

impl Foundation {
    pub fn open_perf_web_css(&mut self, cx: &mut Context<Self>) -> Option<()> {
        let path = self.web_document_path(CSS_FILE)?;
        measurement::record(|m| m.web = Some(Default::default()));
        self.open_document(path, cx);
        Some(())
    }

    pub fn perf_web_css_ready(&self) -> bool {
        self.web_document_ready(CSS_FILE)
            && self.swatches_settled()
            && measurement::record(|m| {
                m.files.iter().any(|file| {
                    Path::new(&file.path).ends_with(CSS_FILE) && file.coloured.is_some()
                })
            })
            .unwrap_or(false)
    }
}

pub fn css_scroll_complete() -> bool {
    measurement::record(|m| m.scroll_samples.len() >= SCROLL_SAMPLES).unwrap_or(false)
}

const RULES: usize = 20_000;
const CSS_COPIES: &[&str] = &["perf/copy-1.css", "perf/copy-2.css", "perf/copy-3.css"];

pub(crate) fn measuring_outline(path: &Path) -> bool {
    path.ends_with(CSS_FILE) && measurement::record(|m| m.web.is_some()).unwrap_or(false)
}

pub(crate) fn record_outline_build(elapsed: std::time::Duration) {
    measurement::record(|m| {
        if let Some(web) = &mut m.web {
            web.outline_build_ms = Some(elapsed.as_secs_f64() * 1000.);
        }
    });
}

impl Foundation {
    pub(crate) fn web_structure_paint(
        &self,
        rows: usize,
    ) -> Option<impl gpui::IntoElement + use<>> {
        use gpui::Styled;
        let doc = self.documents.active()?;
        if rows != RULES || !measuring_outline(&doc.path) {
            return None;
        }
        let scroll = self.structure.scroll.clone();
        Some(
            gpui::canvas(
                |_, _, _| (),
                move |_, _, _, _| {
                    let offset = f32::from(scroll.0.borrow().base_handle.offset().y);
                    measurement::record(|m| {
                        if let Some(web) = &mut m.web {
                            web.structure_rows = rows;
                            if web.scrolling {
                                web.pending_structure = Some((measurement::now(), offset));
                            }
                        }
                    });
                },
            )
            .absolute()
            .size_full(),
        )
    }
}

pub async fn measure_structure_and_index(
    view: &gpui::Entity<Foundation>,
    cx: &mut gpui::AsyncWindowContext,
) -> Result<(), &'static str> {
    use crate::state::{css_definitions::Index, dock::ToolWindowId};
    use std::time::{Duration, Instant};

    // The editor's scroll loop runs for its full window even when 300 samples
    // arrive sooner on a high-refresh display.
    let end = measurement::record(|m| m.scroll_window.take().map(|(_, end)| end)).flatten();
    if let Some(end) = end {
        let remaining = (end - measurement::now()).max(0.) / 1000.;
        cx.background_executor()
            .timer(Duration::from_secs_f64(remaining))
            .await;
    }
    let root = cx
        .update(|window, cx| {
            view.update(cx, |view, cx| {
                if !view.dock.showing(ToolWindowId::Structure) {
                    view.toggle_tool_window(ToolWindowId::Structure, window, cx);
                }
                view.canonical_file_operation_root.clone()
            })
        })
        .map_err(|_| "web perf window closed")?
        .ok_or("web project root")?;
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        if measurement::record(|m| {
            m.web
                .as_ref()
                .is_some_and(|web| web.structure_rows == RULES && web.outline_build_ms.is_some())
        })
        .unwrap_or(false)
        {
            break;
        }
        if Instant::now() >= deadline {
            return Err("Structure did not paint all 20,000 CSS rules");
        }
        cx.background_executor()
            .timer(Duration::from_millis(10))
            .await;
    }

    measurement::record(|m| m.web.as_mut().unwrap().scrolling = true);
    cx.update(|window, _| scroll_structure_frame(window, view.clone(), 1))
        .map_err(|_| "web perf window closed")?;
    let deadline = Instant::now() + Duration::from_secs(12);
    while !structure_scroll_complete() {
        if Instant::now() >= deadline {
            return Err("fewer than 300 submitted Structure scroll frames");
        }
        cx.background_executor()
            .timer(Duration::from_millis(10))
            .await;
    }
    let incoming = crate::web_definition::stylesheet_worker(move |sender| {
        let started = Instant::now();
        let index = Index::build(&root, Default::default(), None, || sender.is_closed())
            .ok()
            .flatten()?;
        let elapsed = started.elapsed().as_secs_f64() * 1000.;
        let copies = CSS_COPIES
            .iter()
            .filter(|path| index.indexed(Path::new(path)))
            .count();
        Some((elapsed, copies))
    })
    .map_err(|_| "could not start the stylesheet worker")?;
    let (elapsed, copies) = match futures::future::select(
        incoming,
        cx.background_executor().timer(Duration::from_secs(30)),
    )
    .await
    {
        futures::future::Either::Left((Ok(Some(measurement)), _)) => measurement,
        _ => return Err("cold stylesheet index did not finish"),
    };
    if copies != CSS_COPIES.len() {
        return Err("cold stylesheet index did not include the three fixture copies");
    }
    measurement::record(|m| {
        let web = m.web.as_mut().unwrap();
        web.scrolling = false;
        web.cold_index_build_ms = Some(elapsed);
        web.cold_index_copies = copies;
    });
    Ok(())
}

fn structure_scroll_complete() -> bool {
    measurement::record(|m| {
        m.web
            .as_ref()
            .is_some_and(|web| web.structure_scroll_frames.len() >= SCROLL_SAMPLES)
    })
    .unwrap_or(false)
}

fn scroll_structure_frame(window: &mut gpui::Window, view: gpui::Entity<Foundation>, step: usize) {
    window.on_next_frame(move |window, cx| {
        measurement::collect(cx);
        if !window.is_window_active() || structure_scroll_complete() {
            return;
        }
        view.update(cx, |view, cx| {
            view.structure
                .scroll
                .scroll_to_item_strict((step * 17) % RULES, gpui::ScrollStrategy::Top);
            cx.notify();
        });
        scroll_structure_frame(window, view, step + 1);
        window.refresh();
    });
}

impl Foundation {
    pub fn start_perf_swatch_scroll(&self) -> Option<()> {
        let doc = self.documents.active()?;
        let mut run = crate::state::measurement::InlayReadings::new(doc.id);
        run.scrolling = true;
        measurement::record(|m| {
            m.web.as_mut()?.swatches = Some(run);
            Some(())
        })
        .flatten()
    }

    pub(crate) fn record_perf_swatch_viewport(
        &self,
        document: crate::state::documents::DocumentId,
        rows: Option<(usize, usize)>,
    ) {
        let Some((first, last)) = rows else { return };
        measurement::record(|m| {
            let Some(run) = m.web.as_mut().and_then(|web| web.swatches.as_mut()) else {
                return;
            };
            let Some(doc) = self.documents.active().filter(|doc| doc.id == document) else {
                return;
            };
            let Some(buffer) = &doc.buffer else { return };
            let viewport = doc.viewport.borrow();
            let start = buffer.line_to_byte(first);
            let end = buffer.line_to_byte(last + 1);
            let visible = viewport
                .inlays
                .swatches(start..=end.saturating_sub(1))
                .len();
            if visible > 0 && viewport.wrap.is_none() {
                run.layout(crate::state::measurement::InlayViewport {
                    first_row: first,
                    rows: last - first + 1,
                    visible_hints: visible,
                    shaped_labels: 0,
                });
            }
        });
    }

    pub fn prepare_perf_swatch_typing(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> Option<()> {
        let doc = self.documents.active()?;
        let id = doc.id;
        let buffer = doc.buffer.as_ref()?;
        let viewport = doc.viewport.borrow();
        let row = viewport.visible.start + 1;
        let pin = viewport
            .inlays
            .swatches(buffer.line_to_byte(row)..=buffer.line_to_byte(row + 1).saturating_sub(1))
            .first()?
            .range
            .end;
        drop(viewport);
        self.place_navigation(id, pin, cx);
        self.focus_editor(window, cx);
        Some(())
    }

    pub fn request_perf_swatch_key(&self) -> Option<()> {
        let version = self.documents.active()?.version + 1;
        measurement::record(|m| {
            m.web
                .as_mut()?
                .swatches
                .as_mut()?
                .request_key(version, measurement::now());
            Some(())
        })
        .flatten()
    }
}

pub fn swatch_scroll_complete() -> bool {
    measurement::record(|m| {
        m.web
            .as_ref()
            .and_then(|web| web.swatches.as_ref())
            .is_some_and(|run| run.scroll.len() >= SCROLL_SAMPLES)
    })
    .unwrap_or(false)
}

pub fn swatch_keys_submitted() -> usize {
    measurement::record(|m| {
        m.web
            .as_ref()
            .and_then(|web| web.swatches.as_ref())
            .map_or(0, |run| run.keystrokes.len())
    })
    .unwrap_or_default()
}

pub fn finish_perf_swatches() -> Result<(), &'static str> {
    measurement::record(|m| {
        m.web
            .as_mut()
            .and_then(|web| web.swatches.as_mut())
            .ok_or("swatch workload missing")?
            .finish()
    })
    .ok_or("swatch measurements disabled")?
}

pub const PICKER_DRAG_SAMPLES: usize = 300;

impl Foundation {
    pub fn prepare_perf_picker_drag(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> Option<()> {
        let doc = self.documents.active()?;
        let buffer = doc.buffer.as_ref()?;
        let viewport = doc.viewport.borrow();
        let row = viewport.visible.start + 1;
        let range = viewport
            .inlays
            .swatches(buffer.line_to_byte(row)..=buffer.line_to_byte(row + 1).saturating_sub(1))
            .first()?
            .range
            .clone();
        drop(viewport);
        self.open_color_picker_for_swatch(range, window, cx)
            .then_some(())
    }

    pub fn perf_picker_hue_bounds(&self) -> Option<gpui::Bounds<gpui::Pixels>> {
        let bounds = self.color_picker.as_ref()?.hue_bounds.get();
        (bounds.size.width.as_f32() > 0.).then_some(bounds)
    }
}

pub fn picker_drag_frames_submitted() -> usize {
    measurement::record(|m| m.web.as_ref().map_or(0, |web| web.picker_drag_frames.len()))
        .unwrap_or_default()
}

pub(crate) fn record_picker_drag_edit(version: u64) {
    measurement::record(|m| {
        if let Some(web) = &mut m.web {
            let edits = web.picker_drag_pending.map_or(1, |(_, edits, _)| edits + 1);
            web.picker_drag_pending = Some((version, edits, None));
        }
    });
}

pub(crate) fn record_picker_drag_paint(version: u64) {
    measurement::record(|m| {
        if let Some((edit, _, paint)) = m
            .web
            .as_mut()
            .and_then(|web| web.picker_drag_pending.as_mut())
            && *edit == version
        {
            *paint = Some(measurement::now());
        }
    });
}

pub const TAILWIND_ROWS: usize = 20_000;

impl Foundation {
    pub fn prepare_perf_tailwind_completion(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        self.close_color_picker(false, window, cx);
        self.focus_editor(window, cx);
        self.web_lsp.seeded_features = true;
        self.sync_completion(window, cx);
        self.close_completion();
        let start = self.documents.active().unwrap().selections.selections[0].head;
        self.edit(
            tempest_text::EditCommand::Insert("bg-"),
            tempest_text::EditKind::Isolated,
            cx,
        );
        let version = self.documents.active().unwrap().version;
        let answer = crate::web_completion::tailwind_scene_answer(
            version,
            (0..TAILWIND_ROWS).map(|row| {
                (
                    format!("bg-demo-{row:05}"),
                    [[239, 68, 68], [56, 189, 248], [52, 211, 153]][row % 3],
                )
            }),
        );
        self.seed_tailwind_completion(answer, None, start, cx);
    }

    pub(crate) fn tailwind_completion_scroll_paint(
        &self,
        count: usize,
    ) -> Option<impl gpui::IntoElement + use<>> {
        use gpui::Styled;
        if count != TAILWIND_ROWS
            || !measurement::record(|m| m.web.as_ref().is_some_and(|web| web.scrolling_tailwind))
                .unwrap_or(false)
        {
            return None;
        }
        let scroll = self.completion_ui.scroll.clone();
        Some(
            gpui::canvas(
                |_, _, _| (),
                move |_, _, _, _| {
                    let offset = f32::from(scroll.0.borrow().base_handle.offset().y);
                    measurement::record(|m| {
                        if let Some(web) = &mut m.web {
                            web.pending_tailwind_scroll = Some((measurement::now(), offset));
                        }
                    });
                },
            )
            .absolute()
            .size_full(),
        )
    }
}

pub async fn measure_tailwind_scroll(
    view: &gpui::Entity<Foundation>,
    cx: &mut gpui::AsyncWindowContext,
) -> Result<(), &'static str> {
    use std::time::{Duration, Instant};
    measurement::record(|m| m.web.as_mut().unwrap().scrolling_tailwind = true);
    cx.update(|window, _| scroll_tailwind_frame(window, view.clone(), 1))
        .map_err(|_| "web perf window closed")?;
    let deadline = Instant::now() + Duration::from_secs(12);
    while !tailwind_scroll_complete() {
        if Instant::now() >= deadline {
            return Err("fewer than 300 submitted Tailwind completion scroll frames");
        }
        cx.background_executor()
            .timer(Duration::from_millis(10))
            .await;
    }
    measurement::record(|m| m.web.as_mut().unwrap().scrolling_tailwind = false);
    Ok(())
}

fn tailwind_scroll_complete() -> bool {
    measurement::record(|m| {
        m.web
            .as_ref()
            .is_some_and(|web| web.tailwind_completion_scroll_frames.len() >= SCROLL_SAMPLES)
    })
    .unwrap_or(false)
}

fn scroll_tailwind_frame(window: &mut gpui::Window, view: gpui::Entity<Foundation>, step: usize) {
    window.on_next_frame(move |window, cx| {
        measurement::collect(cx);
        if !window.is_window_active() || tailwind_scroll_complete() {
            return;
        }
        view.update(cx, |view, cx| {
            view.completion_ui
                .scroll
                .scroll_to_item_strict((step * 37) % TAILWIND_ROWS, gpui::ScrollStrategy::Top);
            cx.notify();
        });
        scroll_tailwind_frame(window, view, step + 1);
        window.refresh();
    });
}

const HTML_FILE: &str = "perf/large.html";
const TAG_KEY_SAMPLES: usize = 100;
const EMMET_TAB_SAMPLES: usize = 100;

pub async fn measure_html_tag_keys(
    view: &gpui::Entity<Foundation>,
    cx: &mut gpui::AsyncWindowContext,
) -> Result<(), &'static str> {
    use std::time::{Duration, Instant};

    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            let path = view
                .web_document_path(HTML_FILE)
                .ok_or("web project root")?;
            view.close_completion();
            view.open_document(path, cx);
            view.focus_editor(window, cx);
            Ok::<(), &'static str>(())
        })
    })
    .map_err(|_| "web perf window closed")??;

    let deadline = Instant::now() + Duration::from_secs(10);
    while !cx
        .update(|_, cx| view.read(cx).web_document_ready(HTML_FILE))
        .map_err(|_| "web perf window closed")?
    {
        if Instant::now() >= deadline {
            return Err("the highlighted perf/large.html fixture");
        }
        cx.background_executor()
            .timer(Duration::from_millis(10))
            .await;
    }

    for index in 0..TAG_KEY_SAMPLES {
        cx.update(|window, cx| {
            view.update(cx, |view, cx| view.prepare_html_tag_key(index, cx))?;
            let view = view.clone();
            window.on_next_frame(move |window, cx| {
                view.update(cx, |view, cx| view.run_html_tag_key(index, window, cx));
            });
            window.refresh();
            Ok::<(), &'static str>(())
        })
        .map_err(|_| "web perf window closed")??;
        let deadline = Instant::now() + Duration::from_secs(2);
        while !measurement::record(|m| {
            m.web
                .as_ref()
                .is_some_and(|web| web.tag_keystrokes.len() > index)
        })
        .unwrap_or(false)
        {
            if Instant::now() >= deadline {
                return Err(if index.is_multiple_of(2) {
                    "a submitted HTML frame with an inserted closing tag"
                } else {
                    "a submitted HTML frame with both tag names edited"
                });
            }
            cx.background_executor()
                .timer(Duration::from_millis(10))
                .await;
        }
    }
    Ok(())
}

impl Foundation {
    fn prepare_html_tag_key(
        &mut self,
        index: usize,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        use tempest_text::{EditCommand, EditKind};

        let buffer = self
            .documents
            .active()
            .and_then(|doc| doc.buffer.as_ref())
            .ok_or("the loaded HTML buffer")?;
        let row = 2 + index / 2;
        let start = buffer.line_to_byte(row);
        if index.is_multiple_of(2) {
            self.select_at(start, false, false, cx);
            self.edit(EditCommand::Insert("<section"), EditKind::Isolated, cx);
        } else {
            self.select_at(start + "<section".len(), false, false, cx);
        }
        Ok(())
    }

    fn run_html_tag_key(
        &mut self,
        index: usize,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        use gpui::EntityInputHandler;

        let opening = index.is_multiple_of(2);
        let (key, expected) = if opening {
            (">", "<section></section>")
        } else {
            ("x", "<sectionx></sectionx>")
        };
        let started = measurement::now();
        self.replace_text_in_range(None, key, window, cx);
        if let Some(doc) = self.documents.active()
            && let Some(buffer) = &doc.buffer
        {
            let start = buffer.line_to_byte(2 + index / 2);
            let matches = buffer
                .slice(start..start + expected.len())
                .is_ok_and(|slice| slice.to_string() == expected);
            if matches && (opening || doc.tag_mirror().is_some()) {
                measurement::record(|m| {
                    if let Some(web) = &mut m.web {
                        web.pending_tag_key = Some((doc.id, doc.version, started, None));
                    }
                });
            }
        }
    }
}

pub async fn measure_emmet_tabs(
    view: &gpui::Entity<Foundation>,
    cx: &mut gpui::AsyncWindowContext,
) -> Result<(), &'static str> {
    use std::time::{Duration, Instant};

    for index in 0..EMMET_TAB_SAMPLES {
        cx.update(|window, cx| {
            view.update(cx, |view, cx| view.prepare_emmet_tab(index, cx))?;
            let view = view.clone();
            window.on_next_frame(move |window, cx| {
                view.update(cx, |view, cx| view.run_emmet_tab(index, window, cx));
            });
            window.refresh();
            Ok::<(), &'static str>(())
        })
        .map_err(|_| "web perf window closed")??;
        let deadline = Instant::now() + Duration::from_secs(2);
        while !measurement::record(|m| {
            m.web
                .as_ref()
                .is_some_and(|web| web.emmet_tabs.len() > index)
        })
        .unwrap_or(false)
        {
            if Instant::now() >= deadline {
                return Err("a submitted HTML frame with the expected Emmet Tab result");
            }
            cx.background_executor()
                .timer(Duration::from_millis(10))
                .await;
        }
    }
    Ok(())
}

impl Foundation {
    fn prepare_emmet_tab(
        &mut self,
        index: usize,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        use tempest_text::{EditCommand, EditKind};

        let doc = self.documents.active().ok_or("the active HTML document")?;
        if !doc.path.ends_with(HTML_FILE) {
            return Err("the active document must be perf/large.html");
        }
        let buffer = doc.buffer.as_ref().ok_or("the loaded HTML buffer")?;
        self.select_at(buffer.line_to_byte(65 + index), false, false, cx);
        self.edit(
            EditCommand::Insert(if index.is_multiple_of(2) {
                "div.foo"
            } else {
                ";"
            }),
            EditKind::Isolated,
            cx,
        );
        Ok(())
    }

    fn run_emmet_tab(&mut self, index: usize, window: &mut gpui::Window, cx: &mut Context<Self>) {
        let expected = if index.is_multiple_of(2) {
            "<div class=\"foo\"></div>"
        } else {
            ";"
        };
        let started = measurement::now();
        self.editor_command(crate::state::actions::ActionId::Indent, window, cx);
        if let Some(doc) = self.documents.active()
            && let Some(buffer) = &doc.buffer
            && buffer.line(65 + index).is_some_and(|line| {
                let line = line.to_string();
                line.starts_with(expected)
                    && (index.is_multiple_of(2) || line[expected.len()..].starts_with([' ', '\t']))
            })
        {
            measurement::record(|m| {
                if let Some(web) = &mut m.web {
                    web.pending_emmet_tab = Some((doc.id, doc.version, started, None));
                }
            });
        }
    }
}

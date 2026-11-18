//! Virtualised, token-styled project rows. Blocking directory reads run only on
//! the background executor and arrive as one shared directory vector.
use crate::state::tooltip::Rect;
use crate::{
    state::tree::{FileTint, ListingRequest, NodeKey, TreeState, file_glyph},
    theme_adapter::{ThemeAdapter, color, length, no_fill, rotation, weight},
};
use gpui::{prelude::*, *};
use gpui_component::scroll::{Scrollbar, ScrollbarMode};
use std::{cell::RefCell, collections::BTreeMap, path::PathBuf, rc::Rc, sync::Arc, time::Duration};

#[derive(Clone)]
pub struct ContextMenuRequest {
    pub key: NodeKey,
    pub path: PathBuf,
    pub folder: bool,
    pub expanded: bool,
    pub pointer: Rect,
    pub label: Rect,
}

pub struct OpenFileRequest(pub PathBuf);
#[derive(Clone, Copy)]
pub enum TreeScene {
    Main,
    Stress,
    LongName,
}
pub struct ProjectTree {
    pub state: TreeState,
    root: PathBuf,
    focused: bool,
    scroll: UniformListScrollHandle,
    scene: Option<TreeScene>,
    scene_ready: bool,
    pub(crate) context_target: Option<NodeKey>,
    labels: Rc<RefCell<BTreeMap<NodeKey, Rect>>>,
}
impl EventEmitter<OpenFileRequest> for ProjectTree {}
impl EventEmitter<ContextMenuRequest> for ProjectTree {}
impl ProjectTree {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut tree = Self {
            state: TreeState::new(root.clone()),
            root,
            focused: true,
            scroll: UniformListScrollHandle::new(),
            scene: None,
            scene_ready: false,
            context_target: None,
            labels: Rc::default(),
        };
        if let Some(request) = tree.state.request_root() {
            tree.load(request, cx);
        }
        tree
    }
    fn load(&mut self, request: ListingRequest, cx: &mut Context<Self>) {
        let path = request.path.clone();
        let requested = crate::measurement::now();
        crate::measurement::record(|m| m.listings_requested += 1);
        let task = cx.background_executor().spawn(async move {
            let started = crate::measurement::now();
            let mut phases = None;
            let result = if crate::measurement::enabled() {
                tempest_project::list_dir_profiled(path).map(|(entries, profile)| {
                    phases = Some((profile.0, profile.1, profile.2));
                    entries
                })
            } else {
                tempest_project::list_dir(path)
            }
            .map(Arc::new)
            .map_err(|e| e.to_string());
            (result, started, crate::measurement::now(), phases)
        });
        cx.spawn(async move |this, cx| {
            let (result, background_started, background_finished, phases_ms) = task.await;
            let completed = crate::measurement::now();
            crate::measurement::record(|m| {
                m.listings.push(crate::state::measurement::Listing {
                    path: request.path.to_string_lossy().into_owned(),
                    requested,
                    completed,
                    background_started,
                    background_finished,
                    phases_ms,
                    entries: result.as_ref().map_or(0, |entries| entries.len()),
                    visible: None,
                })
            });
            let _ = this.update(cx, |this, cx| {
                this.state.complete(&request, result);
                this.advance_scene(cx);
                cx.notify();
            });
        })
        .detach();
    }
    pub fn set_focused(&mut self, focused: bool, cx: &mut Context<Self>) {
        self.focused = focused;
        cx.notify();
    }
    pub fn activate(&mut self, key: NodeKey, cx: &mut Context<Self>) {
        let Some(entry) = self.state.row_for_key(&key) else {
            return;
        };
        let path = entry.path.clone();
        let is_dir = entry.is_dir;
        self.state.select(key.clone());
        if is_dir {
            if let Some(request) = self.state.toggle(&key) {
                self.load(request, cx);
            }
        } else {
            cx.emit(OpenFileRequest(path));
        }
        cx.notify();
    }
    pub fn toggle_target(&mut self, key: &[usize], cx: &mut Context<Self>) {
        if let Some(request) = self.state.toggle(key) {
            self.load(request, cx);
        }
        cx.notify();
    }
    pub fn request_context(&mut self, key: NodeKey, pointer: Rect, cx: &mut Context<Self>) -> bool {
        let Some(entry) = self.state.row_for_key(&key) else {
            return false;
        };
        let Some(label) = self.labels.borrow().get(&key).copied() else {
            return false;
        };
        let request = ContextMenuRequest {
            path: entry.path.clone(),
            folder: entry.is_dir,
            expanded: self.state.is_expanded(&key),
            pointer,
            label,
            key: key.clone(),
        };
        self.context_target = Some(key);
        cx.emit(request);
        cx.notify();
        true
    }
    pub fn request_context_path(&mut self, path: &std::path::Path, cx: &mut Context<Self>) -> bool {
        let Some(key) = self.state.key_for_path(path) else {
            return false;
        };
        let Some(label) = self.labels.borrow().get(&key).copied() else {
            return false;
        };
        self.request_context(
            key,
            Rect {
                x: label.x + label.width,
                y: label.y,
                ..Rect::default()
            },
            cx,
        )
    }
    pub fn arrange(&mut self, scene: TreeScene, cx: &mut Context<Self>) {
        self.scene = Some(scene);
        self.scene_ready = false;
        self.advance_scene(cx);
    }
    pub fn scroll_to_offset(&mut self, offset: f32, cx: &mut Context<Self>) {
        self.scroll
            .0
            .borrow()
            .base_handle
            .set_offset(point(length(0.), length(-offset)));
        cx.notify();
    }
    pub fn scene_ready(&self) -> bool {
        self.scene_ready
    }
    pub fn expand_path(&mut self, relative: &str, cx: &mut Context<Self>) -> bool {
        let Some(key) = self.state.key_for_path(&self.root.join(relative)) else {
            return false;
        };
        if !self.state.is_expanded(&key)
            && let Some(request) = self.state.toggle(&key)
        {
            self.load(request, cx);
        }
        self.state.is_loaded(&key)
    }
    fn advance_scene(&mut self, cx: &mut Context<Self>) {
        match self.scene {
            Some(TreeScene::Main) => {
                if !self.expand_path("src", cx) || !self.expand_path("src/session", cx) {
                    return;
                }
                let Some(key) = self
                    .state
                    .key_for_path(&self.root.join("src/session/store.ts"))
                else {
                    return;
                };
                self.state.select(key);
                self.scene_ready = true;
            }
            Some(TreeScene::LongName) => {
                for path in [
                    "node_modules",
                    "node_modules/typescript",
                    "node_modules/typescript/lib",
                    "node_modules/typescript/lib/zh-cn",
                ] {
                    if !self.expand_path(path, cx) {
                        return;
                    }
                }
                let Some(key) =
                    self.state.key_for_path(&self.root.join(
                        "node_modules/typescript/lib/zh-cn/diagnosticMessages.generated.json",
                    ))
                else {
                    return;
                };
                let Some(index) = self.state.index_for_key(&key) else {
                    return;
                };
                self.state.select(key);
                self.scroll.scroll_to_item(index, ScrollStrategy::Top);
                self.scene_ready = true;
            }
            Some(TreeScene::Stress) => {
                if !self.expand_path("stress", cx) {
                    return;
                }
                self.scroll
                    .scroll_to_item(self.state.len() / 2, ScrollStrategy::Top);
                self.scene_ready = true;
            }
            None => (),
        }
    }
    fn row(&self, index: usize, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let Some(row) = self.state.row(index) else {
            return div().into_any_element();
        };
        let s = &a.scales;
        let c = &a.theme.color;
        let key = row.key.clone();
        let selected = self.state.selected() == Some(key.as_slice());
        let outlined = self.context_target.as_ref() == Some(&key);
        let right_key = key.clone();
        let label_key = key.clone();
        let labels = self.labels.clone();
        let (icon, tint) = if row.entry.is_dir {
            (
                if row.expanded {
                    "icons/folder-open.svg"
                } else {
                    "icons/folder.svg"
                },
                c.folder,
            )
        } else {
            let (icon, tint) = file_glyph(&row.entry.path);
            (
                icon,
                match tint {
                    FileTint::TypeScript => c.file_ts,
                    FileTint::Tsx => c.file_tsx,
                    FileTint::JavaScript => c.file_js,
                    FileTint::Json => c.file_json,
                    FileTint::Default => c.file_default,
                },
            )
        };
        let mut chevron = div()
            .w(length(s.metric.tree_chevron_box))
            .h(length(s.metric.tree_row_height))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center();
        if row.pending {
            let spinner = svg()
                .path("icons/loader-circle.svg")
                .size(length(s.metric.icon_sm))
                .text_color(color(c.text_muted))
                .with_animation(
                    ("tree-spinner", index),
                    Animation::new(Duration::from_millis(s.motion.spinner_period_ms as u64))
                        .repeat(),
                    |icon, progress| icon.with_transformation(rotation(progress)),
                );
            chevron = chevron.child(spinner);
        } else if row.entry.is_dir {
            chevron = chevron.child(
                svg()
                    .path(if row.expanded {
                        "icons/chevron-down.svg"
                    } else {
                        "icons/chevron-right.svg"
                    })
                    .size(length(s.metric.icon_sm))
                    .text_color(color(c.text_muted)),
            );
        }
        div()
            .h(length(s.metric.tree_row_height))
            .px(length(s.space.step_1_5))
            .child(
                div()
                    .id(("tree-row", index))
                    .debug_selector(move || format!("tree-row-{index}"))
                    .h(length(s.metric.tree_row_height))
                    .w_full()
                    .flex()
                    .items_center()
                    .pl(length(row.depth as f32 * s.metric.tree_indent))
                    .pr(length(s.space.step_1_5))
                    .rounded(length(s.radius.sm))
                    .when(selected, |el| {
                        el.bg(color(if self.focused {
                            c.fill_selected
                        } else {
                            c.fill_selected_inactive
                        }))
                    })
                    .when(!selected, |el| {
                        el.hover(|style| style.bg(color(c.fill_hover)))
                    })
                    .when(outlined, |el| {
                        el.child(
                            div()
                                .absolute()
                                .inset(length(s.border.hairline))
                                .rounded(length(s.radius.sm))
                                .border(length(s.border.hairline))
                                .border_color(color(c.border_strong)),
                        )
                    })
                    .relative()
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.request_context(
                                right_key.clone(),
                                Rect {
                                    x: event.position.x.into(),
                                    y: event.position.y.into(),
                                    ..Rect::default()
                                },
                                cx,
                            );
                            cx.stop_propagation();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            if event.modifiers.control {
                                this.request_context(
                                    key.clone(),
                                    Rect {
                                        x: event.position.x.into(),
                                        y: event.position.y.into(),
                                        ..Rect::default()
                                    },
                                    cx,
                                );
                                cx.stop_propagation();
                            } else {
                                this.activate(key.clone(), cx);
                            }
                        }),
                    )
                    .child(chevron)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(length(s.space.step_1_5))
                            .min_w(length(s.space.step_0))
                            .flex_1()
                            .child(
                                svg()
                                    .path(icon)
                                    .size(length(s.metric.icon_md))
                                    .flex_shrink_0()
                                    .text_color(color(tint)),
                            )
                            .child(
                                div()
                                    .min_w(length(s.space.step_0))
                                    .text_ellipsis()
                                    .relative()
                                    .child(row.entry.name.to_string_lossy().into_owned())
                                    .child(
                                        canvas(
                                            move |bounds, _, _| {
                                                labels.borrow_mut().insert(
                                                    label_key,
                                                    Rect {
                                                        x: bounds.origin.x.into(),
                                                        y: bounds.origin.y.into(),
                                                        width: bounds.size.width.into(),
                                                        height: bounds.size.height.into(),
                                                    },
                                                );
                                            },
                                            |_, _, _, _| {},
                                        )
                                        .absolute()
                                        .top(length(s.space.step_0))
                                        .left(length(s.space.step_0))
                                        .size_full(),
                                    ),
                            ),
                    ),
            )
            .into_any_element()
    }
}
impl Render for ProjectTree {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.state.root_loaded() {
            crate::measurement::root_rows();
        }
        let a = cx.global::<ThemeAdapter>();
        let s = &a.scales;
        let c = &a.theme.color;
        div()
            .size_full()
            .flex()
            .flex_col()
            .min_h(length(s.space.step_0))
            .child(
                div()
                    .h(length(s.metric.tree_header_height))
                    .flex_shrink_0()
                    .px(length(s.space.step_3))
                    .flex()
                    .items_center()
                    .text_size(length(s.typography.ui_xs_strong.size))
                    .line_height(length(s.typography.ui_xs_strong.line))
                    .font_weight(weight(&s.typography.ui_xs_strong))
                    .text_color(color(c.text_muted))
                    .child(
                        div()
                            .flex()
                            .gap(length(
                                s.typography.ui_xs_strong.size * s.metric.tree_header_tracking_em,
                            ))
                            .children(
                                crate::state::actions::ActionId::Project
                                    .spec()
                                    .title
                                    .to_uppercase()
                                    .chars()
                                    .map(|c| c.to_string()),
                            ),
                    ),
            )
            .when_some(self.state.root_error().map(str::to_owned), |el, error| {
                el.child(
                    div()
                        .p(length(s.space.step_3))
                        .text_color(color(c.text_secondary))
                        .child(error),
                )
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h(length(s.space.step_0))
                    .child(
                        uniform_list(
                            "project-tree-list",
                            self.state.len(),
                            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                                let a = cx.global::<ThemeAdapter>();
                                range.map(|i| this.row(i, a, cx)).collect()
                            }),
                        )
                        .size_full()
                        .track_scroll(&self.scroll),
                    )
                    .child(
                        Scrollbar::vertical(&self.scroll)
                            .mode(ScrollbarMode::Always)
                            .styles(|style| {
                                style
                                    .track(|style| {
                                        style
                                            .width(length(s.metric.scrollbar_width))
                                            .bg(no_fill())
                                            .border_color(no_fill())
                                    })
                                    .thumb(|style| {
                                        style
                                            .width(length(
                                                s.metric.scrollbar_width - s.metric.scrollbar_inset,
                                            ))
                                            .inset(length(s.metric.scrollbar_inset))
                                            .radius(length(s.radius.full))
                                            .bg(color(c.scrollbar_thumb))
                                    })
                                    .thumb_hover(|style| style.bg(color(c.scrollbar_thumb_hover)))
                                    .thumb_active(|style| style.bg(color(c.scrollbar_thumb_hover)))
                            }),
                    ),
            )
    }
}

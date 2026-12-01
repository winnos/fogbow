//! Own the options popover and apply the resulting workspace edit.
use gpui::{Context as GpuiContext, KeyDownEvent, Window};
use tempest_syntax::SyntaxState;

use crate::{
    foundation::Foundation,
    owned_popup::Owned,
    refactor::{ExtractRename, Origin},
    refactor_gen::{List, script_language},
    state::{
        dialog::Dialog,
        intention_bulb::Target,
        introduce_field::{self, Context, Init, Occurrences, Options, Visibility},
        lsp::{Answer, Query},
        popup::{Effect, Item, Popup},
        refactor::resolve_bytes,
    },
    theme_adapter::ThemeAdapter,
};

pub(crate) struct Session {
    target: Option<Target>,
    context: Context,
    pub(crate) options: Options,
    type_text: Option<String>,
    anchor: usize,
}

impl Session {
    fn rows(&self) -> Vec<Item> {
        let item = |text, enabled| Item { text, enabled };
        let availability = introduce_field::rules(
            &self.context,
            self.options.occurrences,
            self.type_text.is_some(),
        );
        let occurrence = match self.options.occurrences {
            Occurrences::This => "This occurrence".into(),
            Occurrences::All(n) => format!("All {n} occurrences"),
        };
        let mut rows = vec![
            item(format!("Replace · {occurrence}"), true),
            item(
                format!("Initialise in · {}", self.options.init.label()),
                availability.init(self.options.init).is_none(),
            ),
        ];
        if self.context.typescript {
            rows.extend([
                item(
                    format!("Visibility · {}", self.options.visibility.label()),
                    true,
                ),
                item(
                    match self.options.readonly {
                        true => "readonly · On".into(),
                        false if self.options.init == Init::Method => {
                            "readonly · Current method".into()
                        }
                        false => "readonly · Off".into(),
                    },
                    availability.readonly(&self.context, self.options.init),
                ),
            ]);
        }
        rows.extend(Init::ALL.into_iter().filter_map(|init| {
            Some(item(
                format!("{} · {}", init.label(), availability.init(init)?),
                false,
            ))
        }));
        rows
    }

    fn refresh_init(&mut self) {
        let rules = introduce_field::rules(
            &self.context,
            self.options.occurrences,
            self.type_text.is_some(),
        );
        if rules.init(self.options.init).is_some()
            && let Some(init) = Init::ALL
                .into_iter()
                .find(|&init| rules.init(init).is_none())
        {
            self.options.init = init;
        }
        self.options.readonly &= rules.readonly(&self.context, self.options.init);
    }

    fn cycle(&mut self, group: usize, forward: bool) {
        fn next<T: Copy + Eq>(values: &[T], current: T, forward: bool) -> Option<T> {
            let index = values
                .iter()
                .position(|&value| value == current)
                .unwrap_or(0);
            let count = values.len();
            (count > 0).then(|| values[(index + if forward { 1 } else { count - 1 }) % count])
        }
        match group {
            0 => {
                let count = self.context.field.occurrences.len();
                if count > 1 {
                    self.options.occurrences = match self.options.occurrences {
                        Occurrences::This => Occurrences::All(count),
                        Occurrences::All(_) => Occurrences::This,
                    };
                }
            }
            1 => {
                let rules = introduce_field::rules(
                    &self.context,
                    self.options.occurrences,
                    self.type_text.is_some(),
                );
                let choices: Vec<_> = Init::ALL
                    .into_iter()
                    .filter(|&init| rules.init(init).is_none())
                    .collect();
                if let Some(init) = next(&choices, self.options.init, forward) {
                    self.options.init = init;
                }
            }
            2 if self.context.typescript => {
                self.options.visibility =
                    next(&Visibility::ALL, self.options.visibility, forward).unwrap();
            }
            3 if self.context.typescript && self.options.init != Init::Method => {
                self.options.readonly = !self.options.readonly;
            }
            _ => {}
        }
        self.refresh_init();
    }
}

impl Foundation {
    pub(crate) fn open_introduce_field(&mut self, window: &mut Window, cx: &mut GpuiContext<Self>) {
        self.flush_pending_command(cx);
        self.break_edit_run();
        self.sync_language_server(cx);
        let Some(doc) = self.documents.active() else {
            return;
        };
        let Some(buffer) = doc.buffer.as_ref() else {
            return;
        };
        let Some(language) = script_language(&doc.path) else {
            return;
        };
        let tree = doc.syntax.tree(doc.version).cloned().or_else(|| {
            SyntaxState::new(language, buffer)
                .ok()
                .map(|syntax| syntax.snapshot())
        });
        let selection = doc.selections.selections.first().copied();
        let context = tree.as_ref().zip(selection).and_then(|(tree, selection)| {
            Context::new(
                tree,
                buffer,
                selection.range(),
                doc.indentation(&self.settings),
                matches!(language.id, "typescript" | "tsx"),
            )
        });
        let Some((context, selection)) = context.zip(selection) else {
            self.introduce_field_notice(
                "Select an expression inside a class method or field initializer.",
                cx,
            );
            return;
        };
        let target = self.rename_target().or_else(|| self.intentions_target());
        let incoming = target.as_ref().and_then(|target| {
            if !context.typescript
                || introduce_field::rules(&context, Occurrences::This, true)
                    .init(Init::Method)
                    .is_some()
            {
                return None;
            }
            let byte = context.field.hover.as_ref()?.range.start;
            self.intentions_request(target, Query::Hover { byte })
        });
        let options = context.options();
        let session = Session {
            target,
            context,
            options,
            type_text: None,
            anchor: selection.head,
        };
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        let state = Popup::list_only(session.rows(), max);
        self.refactor_gen.introduce_field = Some(session);
        self.refactor_gen.list_bounds.set(Default::default());
        self.open_owned_popup(Owned::IntroduceField, state, window, cx);
        if let Some(incoming) = incoming {
            let generation = self.popup_generation;
            cx.spawn(async move |this, cx| {
                if let Ok(Ok(Answer::Hover(Some(answer)))) = incoming.await {
                    let _ = this.update(cx, |view, cx| {
                        if view.popup_generation != generation
                            || view.owned_popup() != Some(&Owned::IntroduceField)
                        {
                            return;
                        }
                        let session = view.refactor_gen.introduce_field.as_mut().unwrap();
                        session.type_text = session.context.type_text(&answer);
                        session.refresh_init();
                        view.refresh_introduce_field_rows(None, cx);
                    });
                }
            })
            .detach();
        }
    }

    fn introduce_field_notice(&mut self, reason: impl Into<String>, cx: &mut GpuiContext<Self>) {
        self.replace_dialog(Some(Dialog::notice(
            "Introduce Field".into(),
            reason.into(),
        )));
        cx.notify();
    }

    pub(crate) fn introduce_field_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut GpuiContext<Self>,
    ) -> bool {
        let popup = self.popup.as_mut().unwrap();
        match event.keystroke.key.as_str() {
            "up" | "down" => {
                if popup.state.key(&event.keystroke.key) == Effect::Move {
                    popup.scroll.scroll_to_item(
                        popup.state.selected.unwrap(),
                        gpui::ScrollStrategy::Nearest,
                    );
                }
                cx.notify();
            }
            "left" | "right" | "space" => {
                if let Some(row) = popup.state.selected {
                    self.cycle_introduce_field(row, event.keystroke.key != "left", cx);
                }
            }
            "enter" => self.apply_introduce_field(window, cx),
            "escape" => {
                self.refactor_gen.introduce_field = None;
                self.close_popup(window, cx);
            }
            _ => {}
        }
        true
    }

    fn cycle_introduce_field(&mut self, group: usize, forward: bool, cx: &mut GpuiContext<Self>) {
        self.refactor_gen
            .introduce_field
            .as_mut()
            .unwrap()
            .cycle(group, forward);
        self.refresh_introduce_field_rows(Some(group), cx);
    }

    fn refresh_introduce_field_rows(&mut self, row: Option<usize>, cx: &mut GpuiContext<Self>) {
        let rows = self.refactor_gen.introduce_field.as_ref().unwrap().rows();
        let popup = self.popup.as_mut().unwrap();
        let selected = row.or(popup.state.selected);
        popup.state.set_items(rows);
        if let Some(selected) = selected {
            popup.state.select(selected);
            if let Some(row) = popup.state.selected {
                popup
                    .scroll
                    .scroll_to_item(row, gpui::ScrollStrategy::Nearest);
            }
        }
        cx.notify();
    }

    fn apply_introduce_field(&mut self, window: &mut Window, cx: &mut GpuiContext<Self>) {
        let session = self.refactor_gen.introduce_field.as_ref().unwrap();
        let Some(target) = session.target.clone() else {
            return;
        };
        if self
            .rename_target()
            .or_else(|| self.intentions_target())
            .as_ref()
            != Some(&target)
        {
            self.refactor_gen.introduce_field = None;
            self.close_popup(window, cx);
            return;
        }
        let name = session.context.default_name();
        let Some(edit) = introduce_field::edits(
            &session.context,
            session.options,
            &name,
            session.type_text.as_deref(),
        ) else {
            return;
        };
        let Some(root) = &self.canonical_file_operation_root else {
            return;
        };
        let members = introduce_field::member_names(&session.context.field.class);
        let result = resolve_bytes(
            &target.key,
            Some(target.version),
            edit.changes,
            &self.refactor_sources(),
            root,
        );
        self.refactor_gen.introduce_field = None;
        self.close_popup(window, cx);
        match result {
            Ok(mut plan) => {
                plan.label = "Introduce Field".into();
                let mut origin = Origin::new(&plan.label);
                origin.continuation = ExtractRename::new(target, edit.name, &plan)
                    .map(|rename| rename.with_field_members(members));
                self.start_refactor(plan, origin, cx);
            }
            Err(error) => self.introduce_field_notice(error.to_string(), cx),
        }
    }

    pub(crate) fn render_introduce_field(
        &self,
        theme: &ThemeAdapter,
        window: &Window,
        cx: &GpuiContext<Self>,
    ) -> Option<gpui::AnyElement> {
        let session = self.refactor_gen.introduce_field.as_ref()?;
        self.render_refactor_gen_list(
            List {
                id: "introduce-field-options",
                anchor: session.anchor,
                placeholder: "",
                mnemonic: |_| None,
                accept: |view, row, _, cx| view.cycle_introduce_field(row, true, cx),
            },
            theme,
            window,
            cx,
        )
    }
}

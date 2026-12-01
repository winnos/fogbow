//! Refactor This and the fixed Refactor menu share the context-action picker.
use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        dialog::Dialog,
        refactor_menu::Family,
    },
};
use gpui::{Context, Div, KeyDownEvent, Stateful, Window, prelude::*};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    #[default]
    Context,
    Refactor,
    Family(Family),
}

pub(crate) fn register(
    mut element: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    element = element.when(ActionId::RefactorThis.spec().enabled(context, true), |el| {
        el.on_action(cx.listener(|this, _: &actions::RefactorThis, window, cx| {
            this.open_refactor_picker(Mode::Refactor, window, cx);
        }))
    });
    macro_rules! family {
        ($action:ident, $family:ident) => {
            element = element.when(ActionId::$action.spec().enabled(context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::$action, window, cx| {
                    this.open_refactor_picker(Mode::Family(Family::$family), window, cx);
                }))
            });
        };
    }
    family!(ExtractVariable, Variable);
    family!(ExtractConstant, Constant);
    family!(ExtractFunction, Function);
    family!(ExtractTypeAlias, TypeAlias);
    family!(ExtractInterface, Interface);
    family!(InlineSymbol, Inline);
    family!(ConvertExport, Export);
    family!(ConvertParametersToObject, Destructure);
    family!(MoveSymbol, Move);
    element
}

impl Foundation {
    pub(crate) fn refactor_menu_context(&self, context: &mut ActionContext) {
        context.refactor_families = self.intentions_target().as_ref().and_then(|target| {
            let actions = self.cached_intentions(target)?;
            Some(
                Family::ALL
                    .into_iter()
                    .filter(|family| {
                        actions.iter().any(|action| family.matches(action))
                            && (*family != Family::Move || self.move_symbol_eligible(target))
                    })
                    .fold(0, |mask, family| mask | family.bit()),
            )
        });
    }

    /// A disabled native row has no action handler. Give its direct key the
    /// invoked query anyway, since the automatic probe can return fewer actions.
    pub(crate) fn unavailable_refactor_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !(event.keystroke.modifiers.platform || event.keystroke.modifiers.control)
            || !self.editor_focused()
        {
            return false;
        }
        let (bindings, _) = cx.key_bindings().borrow().bindings_for_input(
            std::slice::from_ref(&event.keystroke),
            &window.context_stack(),
        );
        let Some(binding) = bindings.first() else {
            return false;
        };
        let action = binding.action();
        let Some(family) = Family::ALL
            .into_iter()
            .find(|family| actions::action(family.id()).partial_eq(action))
        else {
            return false;
        };
        if !ActionId::RefactorThis
            .spec()
            .enabled(&self.action_context(), true)
        {
            return false;
        }
        self.open_refactor_picker(Mode::Family(family), window, cx);
        true
    }

    pub(crate) fn refactor_unavailable(&mut self, family: Family, cx: &mut Context<Self>) {
        let title = family.id().spec().title.trim_end_matches('…');
        let body = if family == Family::Inline {
            "Inline Function is not available for this symbol".into()
        } else {
            format!("{title} is not available at the caret")
        };
        self.replace_dialog(Some(Dialog::notice(title.into(), body)));
        cx.notify();
    }
}

#[cfg(test)]
#[path = "refactor_popup_tests.rs"]
mod refactor_popup_tests;

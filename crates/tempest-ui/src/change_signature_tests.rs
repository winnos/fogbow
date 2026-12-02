use gpui::{EntityInputHandler, TestAppContext};

use crate::{
    owned_popup::Owned,
    refactor_test_support::Workbench,
    state::change_signature::{Cell, Form},
};

#[gpui::test]
fn form_switches_between_two_native_input_cells(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    work.update(|view, window, cx| {
        view.show_change_signature(
            None,
            Form {
                name: String::new(),
                return_type: "number".into(),
                focus: Cell::Name,
                rows: Vec::new(),
                typescript: true,
                kind: tempest_syntax::call_sites::Kind::Function,
            },
            window,
            cx,
        );
    });
    work.settle();
    work.mark("tiếng");
    assert!(work.bounds("change-signature-dialog").is_some());
    work.update(|view, window, cx| {
        let bounds = view
            .input
            .line_bounds
            .expect("focused cell paints its input");
        assert!(view.bounds_for_range(0..5, bounds, window, cx).is_some());
    });
    work.keys("tab");
    work.read(|view, _| {
        assert!(view.input_composition().is_some());
        assert_eq!(view.line_input.as_ref().unwrap().text(), "tiếng");
        assert_eq!(
            view.refactor_gen.signature.as_ref().unwrap().form.focus,
            Cell::Name
        );
    });
    work.keys("enter tab");
    work.read(|view, _| {
        assert_eq!(view.owned_popup(), Some(&Owned::ChangeSignature));
        assert!(view.input_composition().is_none());
        let form = &view.refactor_gen.signature.as_ref().unwrap().form;
        assert_eq!(form.focus, Cell::ReturnType);
        assert_eq!(form.name, "tiếng");
        assert_eq!(view.line_input.as_ref().unwrap().text(), "number");
    });
    work.mark("kiểu");
    work.keys("escape");
    work.read(|view, _| {
        assert_eq!(view.owned_popup(), Some(&Owned::ChangeSignature));
        assert!(view.input_composition().is_none());
        assert_eq!(view.line_input.as_ref().unwrap().text(), "number");
    });
    work.keys("shift-tab");
    work.read(|view, _| assert_eq!(view.line_input.as_ref().unwrap().text(), "tiếng"));
}

#[gpui::test]
fn form_opens_the_current_signature_and_keeps_cells_across_backdrop_dismissal(
    cx: &mut TestAppContext,
) {
    use crate::refactor_test_support::with_server_capabilities;
    use crate::state::{actions::ActionId, change_signature::Column};

    let source = "export function total(price: number, tax = 1): number { return price + tax; }";
    with_server_capabilities(cx, "", "codeActionProvider=True", |work, _| {
        let path = work.write("pricing.ts", source);
        work.open(&path);
        work.update(|view, _, cx| {
            view.select_at(source.find("total").unwrap(), false, false, cx);
        });
        work.until("Change Signature must be enabled", |work| {
            work.read(|view, _| {
                ActionId::ChangeSignature
                    .spec()
                    .enabled(&view.action_context(), true)
            })
        });
        work.keys("cmd-f6");
        work.until("Change Signature did not open", |work| {
            work.read(|view, _| view.owned_popup() == Some(&Owned::ChangeSignature))
        });
        work.read(|view, _| {
            let form = &view.refactor_gen.signature.as_ref().unwrap().form;
            assert_eq!(form.preview_line(), "total(price: number, tax = 1): number");
        });
        work.keys("tab tab");
        work.mark("giá");
        work.keys("enter alt-down");
        work.read(|view, _| {
            let form = &view.refactor_gen.signature.as_ref().unwrap().form;
            assert_eq!(form.focus, Cell::Param(1, Column::Name));
            assert_eq!(form.rows[1].name, "pricegiá");
            assert!(form.warning().is_some());
        });
        let panel = work.bounds("change-signature-dialog").unwrap();
        crate::git_gutter_tests::click(
            &mut work.visual,
            gpui::point(panel.left() / 2., panel.top() / 2.),
        );
        work.settle();
        assert!(work.read(|view, _| view.owned_popup().is_none()));
        work.keys("cmd-f6");
        work.until("Change Signature did not reopen", |work| {
            work.read(|view, _| view.owned_popup() == Some(&Owned::ChangeSignature))
        });
        work.read(|view, _| {
            let form = &view.refactor_gen.signature.as_ref().unwrap().form;
            assert_eq!(form.rows[1].name, "pricegiá");
        });
    });
}

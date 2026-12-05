use std::fs;

use gpui::{TestAppContext, size};

use crate::{
    keep_awake,
    refactor_test_support::Workbench,
    state::{
        keep_awake::{Held, Mode},
        settings::Settings,
        status_items::{Item, count_label, enabled, keep_awake_tooltip},
        tooltip::Content,
    },
    theme_adapter::{ThemeAdapter, length},
};

const CLUSTER: &str = "status-items";
const KEEP_AWAKE: &str = "status-item-keep-awake";

fn resize(work: &mut Workbench, width: f32) {
    work.visual
        .simulate_resize(size(length(width), length(900.)));
    work.settle();
}

#[test]
fn items_follow_status_bar_order_and_visibility_settings() {
    assert_eq!(
        enabled(&Settings::default()),
        [
            Item::KeepAwake,
            Item::Terminals,
            Item::Ports,
            Item::BackgroundTasks
        ]
    );
    let settings = Settings {
        status_bar_items_keep_awake: false,
        status_bar_items_ports: false,
        ..Settings::default()
    };
    assert_eq!(enabled(&settings), [Item::Terminals, Item::BackgroundTasks]);
    assert_eq!(count_label(99), "99");
    assert_eq!(count_label(100), "99+");
}

#[gpui::test]
fn the_cluster_ends_at_the_status_bar_content_edge(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(dir.path(), cx);
    let path = work.write("note.txt", "first line\n");
    work.open(&path);
    resize(&mut work, 1440.);
    let inset = work.read(|_, cx| length(cx.global::<ThemeAdapter>().scales.space.step_3));
    let bar = work.bounds("statusbar").unwrap();
    let cluster = work.bounds(CLUSTER).unwrap();
    let item = work.bounds(KEEP_AWAKE).unwrap();
    assert_eq!(cluster.right(), bar.right() - inset);
    assert_eq!(item.right(), cluster.right());
    assert!(work.bounds("caret-position").unwrap().right() <= cluster.left());
    assert!(work.bounds("language-server-status").unwrap().right() <= cluster.left());
}

#[gpui::test]
fn status_items_reappear_after_widening_the_window(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(dir.path(), cx);
    let path = work.write("note.txt", "first line\n");
    work.open(&path);
    work.update(|view, _, cx| {
        view.settings_error = Some(tempest_project::jsonc::ConfigError::at(
            "settings.json",
            "",
            0,
            "Long error message ".repeat(100),
        ));
        cx.notify();
    });
    resize(&mut work, 360.);
    assert!(work.bounds(CLUSTER).is_some());
    assert!(work.bounds(KEEP_AWAKE).is_none());
    resize(&mut work, 1440.);
    assert!(work.bounds(KEEP_AWAKE).is_some());
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn choosing_on_persists_the_mode_and_holds_the_assertion(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(dir.path(), cx);
    work.update(|view, _, _| view.config_directory = Some(config.path().into()));
    resize(&mut work, 1440.);
    work.click(KEEP_AWAKE);
    work.read(|view, _| {
        assert!(view.status_item_menu_visible());
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        assert!(rows.iter().map(|row| (row.title(), row.checked)).eq([
            ("Off", true),
            ("While Running", false),
            ("On", false),
        ]));
    });
    work.click("menu-row-0-2");
    let text = fs::read_to_string(config.path().join("settings.json")).unwrap();
    assert!(text.contains("\"keepAwake.mode\": \"on\""));
    work.read(|view, cx| {
        assert_eq!(view.settings.keep_awake_mode, Mode::On);
        assert_eq!(keep_awake::held(cx), Held::On);
        assert_eq!(
            view.tooltips.content_for(KEEP_AWAKE),
            Some(Content::Text(keep_awake_tooltip(Held::On))),
        );
    });
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn hiding_the_item_does_not_release_the_assertion(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(dir.path(), cx);
    work.update(|view, _, cx| {
        view.apply_settings(
            Ok(Settings {
                keep_awake_mode: Mode::On,
                status_bar_items_keep_awake: false,
                ..Settings::default()
            }),
            cx,
        );
    });
    resize(&mut work, 1440.);
    assert!(work.bounds(KEEP_AWAKE).is_none());
    assert_eq!(work.bounds(CLUSTER).unwrap().size.width, length(0.));
    work.read(|_, cx| assert_eq!(keep_awake::held(cx), Held::On));

    work.update(|view, _, cx| {
        view.settings.status_bar_items_terminals = false;
        view.settings.status_bar_items_ports = false;
        view.settings.status_bar_items_background_tasks = false;
        cx.notify();
    });
    work.settle();
    assert!(work.bounds(CLUSTER).is_none());
}

#[test]
fn keep_awake_tooltips_explain_every_state_and_the_sleep_limits() {
    for (held, explanation) in [
        (Held::Off, "is off"),
        (Held::Idle, "waiting for a run, test, or debug session"),
        (
            Held::Active,
            "while a run, test, or debug session is active",
        ),
        (Held::On, "while Tempest is open"),
        (Held::Failed, "could not prevent idle sleep"),
    ] {
        let tooltip = keep_awake_tooltip(held);
        assert!(tooltip.contains(explanation), "{tooltip}");
        assert!(tooltip.contains("display can still sleep"), "{tooltip}");
        assert!(tooltip.contains("closing the lid"), "{tooltip}");
    }
    assert!(keep_awake_tooltip(Held::Failed).contains("retry"));
}

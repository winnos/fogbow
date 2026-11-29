//! File actions appended to the editor and Project tree menus.
use super::{
    actions::{ActionContext, ActionId},
    menu::Row,
};
use std::path::Path;

pub(crate) fn editor_extra(context: &ActionContext, file_name: Option<&str>) -> Vec<Row> {
    let show = Row::action(ActionId::ShowHistory, context, true);
    let run = file_name.and_then(|name| run_file_row(context, name));
    if file_name.is_none() || !show.enabled {
        return run
            .into_iter()
            .flat_map(|row| [Row::separator(), row])
            .collect();
    }
    let mut submenu = Row::separator();
    submenu.label = Some("Local History".into());
    submenu.enabled = true;
    submenu.children.push(show);
    submenu.children.push(Row::action(
        ActionId::ShowHistoryForSelection,
        context,
        true,
    ));
    submenu
        .children
        .push(Row::action(ActionId::PutLabel, context, true));
    let mut rows = vec![Row::separator(), submenu];
    rows.extend(run);
    rows
}

pub(crate) fn tree_extra(context: &ActionContext, file_name: &str, folder: bool) -> Vec<Row> {
    let mut rows = vec![
        Row::separator(),
        Row::action(ActionId::ShowHistory, context, true),
    ];
    if !folder {
        let context = ActionContext {
            run_file: true,
            ..*context
        };
        rows.extend(run_file_row(&context, file_name));
        if super::tsconfig::is_tsconfig(Path::new(file_name)) {
            rows.push(Row::action(ActionId::CompileTypeScript, &context, true));
        }
    }
    rows
}

fn run_file_row(context: &ActionContext, file_name: &str) -> Option<Row> {
    let mut row = Row::action(ActionId::RunFile, context, true);
    if !row.enabled || !tempest_run::typescript::is_runnable(Path::new(file_name)) {
        return None;
    }
    row.label = Some(format!("Run '{}'", super::label::single_line(file_name)));
    Some(row)
}

pub(crate) fn install_tree_row(
    context: &ActionContext,
    path: &Path,
    root: Option<&Path>,
    folder: bool,
) -> Option<Row> {
    if folder || path.file_name()? != "package.json" || path.parent() != root {
        return None;
    }
    Some(Row::action(ActionId::RunInstall, context, true))
}

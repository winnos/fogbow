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

pub(crate) fn git_editor_rows(context: &ActionContext, annotated: bool) -> Vec<Row> {
    let mut rows = git_rows(
        context,
        &[
            ActionId::GitShowHistory,
            ActionId::GitShowHistoryForSelection,
        ],
    );
    if let Some(submenu) = rows.last_mut()
        && ActionId::Annotate.spec().enabled(context, true)
    {
        let mut row = Row::action(ActionId::Annotate, context, true);
        if annotated {
            row.label = Some("Close Annotations".into());
        }
        submenu.children.push(row);
    }
    rows
}

pub(crate) fn git_tree_rows(context: &ActionContext) -> Vec<Row> {
    git_rows(context, &[ActionId::GitShowHistory])
}

fn git_rows(context: &ActionContext, actions: &[ActionId]) -> Vec<Row> {
    if !ActionId::GitShowHistory.spec().enabled(context, true) {
        return Vec::new();
    }
    let mut submenu = Row::separator();
    submenu.label = Some("Git".into());
    submenu.enabled = true;
    submenu.children = actions
        .iter()
        .map(|&id| Row::action(id, context, true))
        .collect();
    vec![Row::separator(), submenu]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tree_git_submenu_offers_show_history_for_files_and_folders() {
        let context = ActionContext {
            git_repo: true,
            git_history_target: true,
            ..Default::default()
        };
        let rows = git_tree_rows(&context);
        let [show] = rows[1].children.as_slice() else {
            panic!("expected one action in the tree Git submenu");
        };
        assert_eq!(show.action, Some(ActionId::GitShowHistory));
        assert!(show.enabled);
    }

    #[test]
    fn there_is_no_git_submenu_without_a_repository() {
        let context = ActionContext {
            git_history_target: true,
            git_history_selection: true,
            ..Default::default()
        };
        assert!(git_editor_rows(&context, false).is_empty());
        assert!(git_tree_rows(&context).is_empty());
    }
}

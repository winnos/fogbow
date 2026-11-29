//! File actions appended to the editor and Project tree menus.
use super::{
    actions::{ActionContext, ActionId},
    menu::Row,
};

pub(crate) fn editor_extra(context: &ActionContext, file_name: Option<&str>) -> Vec<Row> {
    let show = Row::action(ActionId::ShowHistory, context, true);
    if file_name.is_none() || !show.enabled {
        return Vec::new();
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
    vec![Row::separator(), submenu]
}

pub(crate) fn tree_extra(context: &ActionContext, _file_name: &str, _folder: bool) -> Vec<Row> {
    vec![
        Row::separator(),
        Row::action(ActionId::ShowHistory, context, true),
    ]
}

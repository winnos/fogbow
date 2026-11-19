pub mod actions;
pub mod assets;
pub mod foundation;
pub mod specimen;
pub mod state;
pub mod theme_adapter;

pub mod tooltip;

pub mod tree;

pub mod measurement;

pub mod dialog;
mod tabs;

mod document_view;

mod menu;

mod toolbar;

mod editor;

mod input;

mod ime;
mod syntax;
mod trust;
mod lsp;
mod diagnostics;
mod navigation;
mod history;

#[cfg(test)]
mod save_tests;
#[cfg(test)]
mod quit_tests;
mod quitting;
#[cfg(test)]
mod tab_menu_tests;

mod tab_closing;
#[cfg(test)]
mod status_tests;

use std::path::Path;
use tempest_todo::{Patterns, TodoItem, scan_text};

#[path = "todo/container.rs"]
mod container;
#[path = "todo/continuation.rs"]
mod continuation;
#[path = "todo/incremental.rs"]
mod incremental;
#[path = "todo/index.rs"]
mod index;
#[path = "todo/lexer.rs"]
mod lexer;
#[path = "todo/pattern.rs"]
mod pattern;
#[path = "todo/regex_literal.rs"]
mod regex_literal;

fn scan(path: &str, source: &str) -> Vec<TodoItem> {
    scan_text(Path::new(path), source, &Patterns::new(&[]).unwrap()).unwrap()
}

fn texts(items: &[TodoItem]) -> Vec<&str> {
    items.iter().map(|item| item.text.as_str()).collect()
}

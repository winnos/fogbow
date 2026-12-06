use tempest_syntax::python_symbols::{Kind, LIMIT, outline};

#[test]
fn classes_methods_and_functions_nest_by_depth() {
    let (items, truncated) = outline(
        "class M:\n    def method(self):\n        def local(): pass\n    class N:\n        def nested(self): pass\ndef function(): pass\n",
    );
    assert!(!truncated);
    assert_eq!(
        items
            .iter()
            .map(|symbol| (symbol.name.as_str(), symbol.kind, symbol.depth))
            .collect::<Vec<_>>(),
        [
            ("M", Kind::Class, 0),
            ("method", Kind::Method, 1),
            ("local", Kind::Function, 2),
            ("N", Kind::Class, 1),
            ("nested", Kind::Method, 2),
            ("function", Kind::Function, 0),
        ]
    );
}

#[test]
fn a_decorated_definition_uses_the_decorated_range() {
    let source = "@example\n@other(1)\ndef f():\n    pass\n";
    let (items, truncated) = outline(source);
    assert!(!truncated);
    assert_eq!(items.len(), 1);
    assert_eq!(&source[items[0].range.clone()], source.trim_end());
    assert_eq!(&source[items[0].selection.clone()], "f");
}

#[test]
fn async_definitions_are_listed() {
    let (items, _) = outline(
        "async def serve(): pass\nclass C:\n    @decorator\n    async def read(self): pass\n",
    );
    assert_eq!(items[0].name, "serve");
    assert_eq!(items[0].kind, Kind::Function);
    assert_eq!(items[2].name, "read");
    assert_eq!(items[2].kind, Kind::Method);
}

#[test]
fn module_assignments_are_variables_and_local_ones_are_not() {
    let (items, _) = outline(
        "TOP: int = 1\nA, B = (2, 3)\nC = D = 4\nclass Scope:\n    field = 2\n    def run(self):\n        local = 3\nobject.field = 5\n",
    );
    assert_eq!(
        items
            .iter()
            .filter(|item| item.kind == Kind::Variable)
            .map(|item| item.name.as_str())
            .collect::<Vec<_>>(),
        ["TOP", "A", "B", "C", "D"]
    );
}

#[test]
fn the_outline_stops_at_the_limit() {
    let source = "value = 1\n".repeat(LIMIT + 1);
    let (items, truncated) = outline(&source);
    assert_eq!(items.len(), LIMIT);
    assert!(truncated);
}

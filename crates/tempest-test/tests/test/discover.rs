use std::path::Path;

use tempest_test::{Modifier, NodeKind, RunnerKind, TestNode, list_tests, list_tests_for};

const JEST_MATH: &str = r#"describe('math', () => {
  describe('add', () => {
    it('adds two numbers', () => {
      expect(1 + 2).toBe(3);
    });
    it('fails on purpose', () => {
      expect(1 + 1).toBe(3);
    });
  });
  it.skip('is skipped', () => {});
  it.todo('is planned');
  it.each([[1, 1], [2, 2]])('echoes %i', (a, b) => {
    expect(a).toBe(b);
  });
});
test('top level (parens) passes', () => {
  console.log('hello from test');
  expect(true).toBe(true);
});"#;

fn js(source: &str) -> Vec<TestNode> {
    list_tests(Path::new("sample.test.js"), source)
}

#[test]
fn cypress_lists_mocha_bdd_aliases_and_modifiers() {
    let source = "context.only('page', () => { specify.skip('renders', () => {}); });";
    let listed = list_tests_for(RunnerKind::Cypress, Path::new("page.cy.js"), source);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name.as_deref(), Some("page"));
    assert_eq!(listed[0].kind, NodeKind::Suite);
    assert_eq!(listed[0].modifier, Some(Modifier::Only));
    assert_eq!(listed[0].children.len(), 1);
    let test = &listed[0].children[0];
    assert_eq!(test.name.as_deref(), Some("renders"));
    assert_eq!(test.kind, NodeKind::Test);
    assert_eq!(test.modifier, Some(Modifier::Skip));
}

#[test]
fn karma_lists_focused_and_skipped_jasmine_aliases() {
    let source = "fdescribe('focused', () => {\n  fit('runs', () => {});\n});\nxdescribe('skipped', () => {\n  xit('skips', () => {});\n});";
    let path = Path::new("sample.test.js");
    let nodes = list_tests_for(RunnerKind::Karma, path, source);
    assert_eq!(nodes.len(), 2);
    for (index, (suite, test, modifier)) in [
        ("focused", "runs", Modifier::Only),
        ("skipped", "skips", Modifier::Skip),
    ]
    .into_iter()
    .enumerate()
    {
        let node = &nodes[index];
        let line = index as u32 * 3 + 1;
        assert_eq!(node.kind, NodeKind::Suite);
        check(node, suite, line, Some(modifier), false);
        assert_eq!(node.children.len(), 1);
        assert_eq!(node.children[0].kind, NodeKind::Test);
        check(&node.children[0], test, line + 1, Some(modifier), false);
    }
    assert!(list_tests_for(RunnerKind::Jest, path, source).is_empty());
}

fn check(node: &TestNode, name: &str, line: u32, modifier: Option<Modifier>, dynamic: bool) {
    assert_eq!(node.name.as_deref(), Some(name));
    assert_eq!(node.line, line);
    assert_eq!(node.modifier, modifier);
    assert_eq!(node.dynamic, dynamic);
}

#[test]
fn lists_nested_describe_and_it_with_lines() {
    let nodes = js(JEST_MATH);
    assert_eq!(nodes.len(), 2);
    let math = &nodes[0];
    check(math, "math", 1, None, false);
    assert_eq!(math.kind, NodeKind::Suite);
    assert_eq!(math.children.len(), 4);
    let add = &math.children[0];
    check(add, "add", 2, None, false);
    assert_eq!(add.kind, NodeKind::Suite);
    assert_eq!(add.children.len(), 2);
    check(&add.children[0], "adds two numbers", 3, None, false);
    check(&add.children[1], "fails on purpose", 6, None, false);
    assert!(add.children.iter().all(|node| node.kind == NodeKind::Test));
    check(
        &math.children[1],
        "is skipped",
        10,
        Some(Modifier::Skip),
        false,
    );
    check(
        &math.children[2],
        "is planned",
        11,
        Some(Modifier::Todo),
        false,
    );
    check(&math.children[3], "echoes %i", 12, None, true);
    check(&nodes[1], "top level (parens) passes", 16, None, false);
}

#[test]
fn accepts_test_and_suite_aliases() {
    let nodes = js("suite('group', () => test('example', fn));");
    assert_eq!(nodes[0].kind, NodeKind::Suite);
    assert_eq!(nodes[0].children[0].kind, NodeKind::Test);
    assert_eq!(nodes[0].children[0].name.as_deref(), Some("example"));
}

#[test]
fn discover_mocha_bdd_context_and_specify_with_lines() {
    let source = "context.only('group', () => {\n  specify.skip('example', fn);\n});";
    let nodes = list_tests_for(RunnerKind::Mocha, Path::new("sample.test.js"), source);
    assert_eq!(nodes.len(), 1);
    check(&nodes[0], "group", 1, Some(Modifier::Only), false);
    assert_eq!(nodes[0].kind, NodeKind::Suite);
    assert_eq!(nodes[0].children.len(), 1);
    let test = &nodes[0].children[0];
    check(test, "example", 2, Some(Modifier::Skip), false);
    assert_eq!(test.kind, NodeKind::Test);
    assert!(js(source).is_empty());
}

#[test]
fn discover_mocha_tdd_suites_and_tests() {
    let source = "suite('group', () => {\n  test.only('example', fn);\n});";
    let nodes = list_tests_for(RunnerKind::Mocha, Path::new("sample.test.js"), source);
    assert_eq!(nodes.len(), 1);
    check(&nodes[0], "group", 1, None, false);
    assert_eq!(nodes[0].kind, NodeKind::Suite);
    let test = &nodes[0].children[0];
    check(test, "example", 2, Some(Modifier::Only), false);
    assert_eq!(test.kind, NodeKind::Test);
}

#[test]
fn discover_playwright_describe_declarations_and_ignores_controls() {
    let source = r#"test.describe('math', () => {
  test.describe.parallel('add', () => {
    test.beforeEach('setup', () => {});
    test('adds', async () => { await test.step('step', () => {}); });
    test.skip('skips', () => {});
    test.fixme('planned', () => {});
    test.fixme(true, 'annotation');
    test.describe.configure({ retries: 0 });
  });
});
test.use({ locale: 'en' });
test.extend({});
test.slow();
test.setTimeout(1000);
test.info();
test.afterEach('cleanup', () => {});
test.beforeAll('setup suite', () => {});
test.afterAll('cleanup suite', () => {});
test.only('outside', () => {});"#;
    let path = Path::new("math.spec.ts");
    let nodes = list_tests_for(RunnerKind::Playwright, path, source);
    assert_eq!(nodes.len(), 2);
    check(&nodes[0], "math", 1, None, false);
    check(&nodes[1], "outside", 19, Some(Modifier::Only), false);
    assert_eq!(nodes[0].kind, NodeKind::Suite);
    let add = &nodes[0].children[0];
    check(add, "add", 2, None, false);
    assert_eq!(add.kind, NodeKind::Suite);
    assert_eq!(add.children.len(), 3);
    check(&add.children[0], "adds", 4, None, false);
    check(&add.children[1], "skips", 5, Some(Modifier::Skip), false);
    check(&add.children[2], "planned", 6, Some(Modifier::Skip), false);
    let default = list_tests(path, source);
    assert_eq!(default[0].kind, NodeKind::Test);
    assert_eq!(default[0].name.as_deref(), Some("math"));
    assert!(default[0].children.is_empty());
    assert_eq!(default.len(), 10);
}

#[test]
fn discover_playwright_suite_modifiers_match_their_declarations() {
    let source = r#"test.describe.serial('serial', () => {});
test.describe.parallel.only('parallel', () => {});
test.describe.only('only', () => {});
test.describe.skip('skip', () => {});
test.describe.fixme('fixme', () => {});
test.describe.configure({ mode: 'serial' });"#;
    let nodes = list_tests_for(RunnerKind::Playwright, Path::new("m.spec.ts"), source);
    assert_eq!(nodes.len(), 5);
    for (index, (name, modifier)) in [
        ("serial", None),
        ("parallel", Some(Modifier::Only)),
        ("only", Some(Modifier::Only)),
        ("skip", Some(Modifier::Skip)),
        ("fixme", Some(Modifier::Skip)),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(nodes[index].kind, NodeKind::Suite);
        check(&nodes[index], name, index as u32 + 1, modifier, false);
    }
}

#[test]
fn marks_only_skip_and_todo() {
    let nodes =
        js("it.only.skip('one', fn); test.skip.only('two', fn); test.concurrent.todo('three');");
    assert_eq!(
        nodes.iter().map(|node| node.modifier).collect::<Vec<_>>(),
        [
            Some(Modifier::Only),
            Some(Modifier::Skip),
            Some(Modifier::Todo)
        ]
    );
}

#[test]
fn marks_each_rows_dynamic_for_call_and_template_forms() {
    let nodes = js("it.each(rows)('array %s', fn); test.each`a | b\n${1} | ${2}`('tag $a', fn);");
    assert_eq!(nodes.len(), 2);
    check(&nodes[0], "array %s", 1, None, true);
    check(&nodes[1], "tag $a", 1, None, true);
}

#[test]
fn a_computed_name_is_dynamic_without_a_name() {
    let nodes = js("test(prefix + suffix, fn); it(`prefix ${suffix}`, fn);");
    assert_eq!(nodes.len(), 2);
    assert!(nodes.iter().all(|node| node.name.is_none() && node.dynamic));
}

#[test]
fn resolves_string_escapes_and_plain_template_names() {
    let nodes =
        js(r#"test('back\\ slash\' quote\" line\n tab\t \q', fn); test(`plain \` name`, fn);"#);
    check(
        &nodes[0],
        "back\\ slash' quote\" line\n tab\t q",
        1,
        None,
        false,
    );
    check(&nodes[1], "plain ` name", 1, None, false);
}

#[test]
fn does_not_list_calls_inside_a_test_body() {
    let nodes = js("it('outer', () => test('inner', fn));");
    assert_eq!(nodes.len(), 1);
    assert!(nodes[0].children.is_empty());
}

#[test]
fn finds_tests_inside_a_loop_callback_in_a_suite() {
    let nodes = js("describe('suite', () => rows.forEach(row => it('case', fn)));");
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].children.len(), 1);
    assert_eq!(nodes[0].children[0].name.as_deref(), Some("case"));
}

#[test]
fn parses_typescript_and_tsx_sources() {
    let typed = list_tests(
        Path::new("math.test.ts"),
        "const n: number = 1; it('typed', (): void => {});",
    );
    check(&typed[0], "typed", 1, None, false);
    let jsx = list_tests(Path::new("view.test.tsx"), "it('renders', () => <main />);");
    check(&jsx[0], "renders", 1, None, false);
}

#[test]
fn survives_a_syntax_error() {
    let nodes = js("const = ;\ntest('after error', fn);");
    assert_eq!(nodes.len(), 1);
    check(&nodes[0], "after error", 2, None, false);
}

#[test]
fn an_unsupported_extension_lists_nothing() {
    for file in ["tests.txt", "tests.json"] {
        assert!(list_tests(Path::new(file), "it('case', fn)").is_empty());
    }
}

#[test]
fn decodes_unicode_hex_and_simple_name_escapes() {
    let nodes = js(r#"test('caf\u00e9 \u{1F680} \x21 \uD83D\uDE00', fn);
test('a\b\f\n\r\t\v\0z', fn);
test('\uD800', fn);
test('\u{110000}', fn);"#);
    assert_eq!(nodes.len(), 4);
    check(&nodes[0], "café 🚀 ! 😀", 1, None, false);
    check(&nodes[1], "a\u{8}\u{c}\n\r\t\u{b}\0z", 2, None, false);
    assert!(
        nodes[2..]
            .iter()
            .all(|node| node.dynamic && node.name.is_none())
    );
}

#[test]
fn cargo_discovers_test_functions_and_inline_modules_with_source_lines() {
    let source = "\
#[tool::ignore] #[test]
fn top_level() {}
#[allow(dead_code)]
fn helper() {}
#[cfg(test)]
mod tests {
    #[tokio::test(flavor = \"current_thread\")]
    #[ignore = \"pending\"]
    /** Test docs. */
    /// More test docs.
    async fn r#type() {}
    mod nested {
        #[ignore]
        #[test]
        fn leaf() {}
    }
    mod empty { fn helper() {} }
    mod external;
}
mod another { #[test] fn leaf() {} }
impl Thing {
    #[test]
    fn not_a_free_function() {}
}
fn ordinary() { #[test] fn not_in_libtest() {} }
#[test]
const NOT_A_FUNCTION: u32 = 0;
fn no_attribute() {}
#[tool::not_a_test]
fn wrong_attribute() {}";
    let file = Path::new("src/lib.rs");
    let nodes = list_tests_for(RunnerKind::Cargo, file, source);
    let [top_level, tests, another] = nodes.as_slice() else {
        panic!("expected one test and two suites, got {nodes:?}");
    };
    assert_eq!(top_level.kind, NodeKind::Test);
    check(top_level, "top_level", 2, None, false);
    assert_eq!(tests.kind, NodeKind::Suite);
    check(tests, "tests", 6, None, false);
    let [raw, nested] = tests.children.as_slice() else {
        panic!(
            "expected a test and a nested suite, got {:?}",
            tests.children
        );
    };
    assert_eq!(raw.kind, NodeKind::Test);
    check(raw, "r#type", 11, Some(Modifier::Skip), false);
    assert_eq!(nested.kind, NodeKind::Suite);
    check(nested, "nested", 12, None, false);
    let [leaf] = nested.children.as_slice() else {
        panic!("expected one nested test, got {:?}", nested.children);
    };
    assert_eq!(leaf.kind, NodeKind::Test);
    check(leaf, "leaf", 15, Some(Modifier::Skip), false);
    assert_eq!(another.kind, NodeKind::Suite);
    check(another, "another", 20, None, false);
    assert_eq!(another.children.len(), 1);
    check(&another.children[0], "leaf", 20, None, false);
    assert!(list_tests_for(RunnerKind::Cargo, Path::new("lib.ts"), source).is_empty());
    assert!(list_tests_for(RunnerKind::Jest, file, "fn f() { test(\"js\"); }").is_empty());
}

#[test]
fn cargo_discovery_names_match_libtest_source_keys_and_in_file_chains() {
    use tempest_test::libtest::{Event, Parser, Target, resolve_test};

    let headers = [
        "Running unittests src/lib.rs (target/debug/build/member/hash/out/member-hash)",
        "Running src/lib.rs (target/debug/deps/member-hash)",
    ];
    let root = Path::new("/project/member");
    let module = Path::new("src/helpers/mod.rs");
    let nodes = list_tests_for(
        RunnerKind::Cargo,
        module,
        "mod checks { #[test] fn r#type() {} }",
    );
    let [suite] = nodes.as_slice() else {
        panic!("expected one suite, got {nodes:?}");
    };
    let [test] = suite.children.as_slice() else {
        panic!("expected one child test, got {:?}", suite.children);
    };
    let listed = [suite.name.clone().unwrap(), test.name.clone().unwrap()];

    for header in headers {
        let mut parser = Parser::default();
        let events = parser.push_line(header);
        let [Event::TargetStarted(target @ Target::Executable { source, .. })] = events.as_slice()
        else {
            panic!("expected an executable target for {header}, got {events:?}");
        };
        assert_eq!(source, Path::new("src/lib.rs"));
        parser.push_line("running 1 test");
        let events = parser.push_line("test helpers::checks::r#type ... ok");
        let [Event::TestFinished { name, .. }] = events.as_slice() else {
            panic!("expected one finished test, got {events:?}");
        };
        let resolved = resolve_test(target, name, root, source, &[module.to_owned()]);
        assert_eq!(resolved.file, root.join(module));
        assert_eq!(resolved.names, listed);
        assert_eq!(
            tempest_test::name_filter(RunnerKind::Cargo, &[resolved.names]),
            "^checks::r#type$"
        );
    }
}

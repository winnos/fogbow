use crate::protocol::SourceBreakpoint;
use std::borrow::Cow;

pub(crate) fn encode(breakpoint: &SourceBreakpoint) -> Cow<'_, SourceBreakpoint> {
    let (Some(condition), Some(message)) = (&breakpoint.condition, &breakpoint.log_message) else {
        return Cow::Borrowed(breakpoint);
    };
    if condition.is_empty() {
        return Cow::Borrowed(breakpoint);
    }
    // js-debug selects one breakpoint kind, giving condition precedence over logMessage.
    // A side-effecting condition can log and return false even when the predicate matches.
    let log = console_log(message);
    let condition =
        format!("(() => {{ try {{ if ((\n{condition}\n)) {log}; }} catch {{}} return false; }})()");
    Cow::Owned(SourceBreakpoint {
        line: breakpoint.line,
        condition: Some(condition),
        hit_condition: breakpoint.hit_condition.clone(),
        log_message: None,
    })
}

fn console_log(mut message: &str) -> String {
    if !message.contains('{') {
        return format!("console.log({})", serde_json::json!(message));
    }
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&tree_sitter_javascript::LANGUAGE.into())
        .expect("workspace JavaScript grammar matches the parser");
    let mut format = String::new();
    let mut expressions = String::new();
    while let Some(open) = message.find('{') {
        let (literal, rest) = message.split_at(open);
        format.push_str(&literal.replace('%', "%%"));
        if let Some(tree) = parser.parse(rest, None)
            && let Some(block) = tree.root_node().named_child(0)
            && block.kind() == "statement_block"
            && block.start_byte() == 0
            && !block.has_error()
            && block.named_child_count() > 0
        {
            let end = block.end_byte();
            let expression = &rest[1..end - 1];
            format.push_str("%O");
            expressions.push_str(&format!(", (\n{expression}\n)"));
            message = &rest[end..];
        } else {
            format.push('{');
            message = &rest[1..];
        }
    }
    if expressions.is_empty() {
        format = format.replace("%%", "%");
        format.push_str(message);
    } else {
        format.push_str(&message.replace('%', "%%"));
    }
    format!("console.log({}{expressions})", serde_json::json!(format))
}

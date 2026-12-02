use std::{collections::HashSet, ops::Range};

use tempest_lsp::{
    code_action::{Action, Delivered, Purpose},
    lifecycle::Encoding,
};
use tempest_syntax::{
    SyntaxState,
    class_shape::{ClassShape, class_at},
    language_for_path,
};
use tempest_text::{Buffer, Change};

use super::AccessorTarget;
use crate::state::{
    lsp::{Answer, Query},
    refactor::{EditPlan, resolve_bytes, resolve_with_source},
};

#[derive(Default)]
pub struct Implementations {
    names: Vec<String>,
    fixes: Vec<Fix>,
}

#[derive(Default)]
struct Fix {
    insertions: Vec<Insertion>,
    supporting: Vec<Change>,
}

struct Insertion {
    change: Change,
    members: Vec<(Option<usize>, Range<usize>)>,
}

impl Implementations {
    pub fn names(&self) -> &[String] {
        &self.names
    }

    pub fn plan(
        &self,
        target: AccessorTarget<'_>,
        selected: impl IntoIterator<Item = usize>,
    ) -> Result<EditPlan, String> {
        let selected = selected.into_iter().collect::<HashSet<_>>();
        let mut changes = Vec::<Change>::new();
        for fix in &self.fixes {
            let mut selected_fix = false;
            for insertion in &fix.insertions {
                let Some(text) = insertion.selected_text(&selected) else {
                    continue;
                };
                selected_fix = true;
                let range = insertion.change.range.clone();
                if range.is_empty()
                    && let Some(previous) = changes.iter_mut().find(|change| change.range == range)
                {
                    *previous = Change::new(range, format!("{}{text}", previous.text()));
                } else {
                    changes.push(Change::new(range, text));
                }
            }
            if selected_fix {
                for change in &fix.supporting {
                    if !changes.contains(change) {
                        changes.push(change.clone());
                    }
                }
            }
        }
        resolve_bytes(
            target.key,
            Some(target.version),
            changes,
            target.sources,
            target.root,
        )
        .map_err(|error| error.to_string())
    }
}

impl Insertion {
    fn selected_text(&self, selected: &HashSet<usize>) -> Option<String> {
        let first = &self.members.first()?.1;
        let text = self.change.text();
        let mut output = text[..first.start].to_owned();
        let mut previous_end = first.start;
        let mut any = false;
        for (index, range) in &self.members {
            if index.is_some_and(|index| selected.contains(&index)) {
                if any {
                    output.push_str(&text[previous_end..range.start]);
                }
                output.push_str(&text[range.clone()]);
                any = true;
            }
            previous_end = range.end;
        }
        output.push_str(&text[previous_end..]);
        any.then_some(output)
    }
}

pub fn is_implementation_fix(action: &Action) -> bool {
    let Some(command) = action.command.as_ref() else {
        return false;
    };
    let Some(arguments) = command.arguments.as_ref().and_then(|args| args.first()) else {
        return false;
    };
    action.is_supported()
        && command.command == "_typescript.applyCodeActionCommand"
        && matches!(
            arguments["action"]["fixName"].as_str(),
            Some(
                "fixClassIncorrectlyImplementsInterface"
                    | "fixClassDoesntImplementInheritedAbstractMember"
            )
        )
        && arguments["action"]["commands"]
            .as_array()
            .is_none_or(Vec::is_empty)
}

pub async fn implementations(
    target: AccessorTarget<'_>,
    class: &ClassShape,
    mut request: impl AsyncFnMut(Query) -> Result<Answer, String>,
) -> Result<Implementations, String> {
    let name = class.name.as_ref().ok_or("Class name required")?;
    let mut codes = Vec::new();
    if !class.extends.is_empty() {
        codes.push(2515);
    }
    if !class.implements.is_empty() {
        codes.push(2420);
    }
    let Answer::CodeActions(actions) = request(Query::CodeFixes {
        range: name.range.clone(),
        codes,
    })
    .await?
    else {
        return Err("TypeScript did not return implementation actions".into());
    };
    let mut result = Implementations::default();
    for action in actions.into_iter().filter(is_implementation_fix) {
        let Answer::Delivered(delivered) = request(Query::Deliver {
            action,
            purpose: Purpose::Preview,
        })
        .await?
        else {
            return Err("TypeScript did not return implementation edits".into());
        };
        let (edit, source) = match delivered {
            Delivered::Edit { edit, source, .. }
            | Delivered::EditThenCommand { edit, source, .. } => (edit, source),
            _ => return Err("TypeScript did not return implementation edits".into()),
        };
        let encoding = match source {
            tempest_lsp::code_action::EditSource::TsserverRequest => Encoding::Utf16,
            _ => target.encoding,
        };
        let plan = resolve_with_source(&edit, encoding, target.sources, target.root, source)
            .map_err(|error| error.to_string())?;
        let [file] = plan.files.as_slice() else {
            return Err("TypeScript did not return edits for the selected class".into());
        };
        if !plan.conflicts.is_empty()
            || !plan.ops.is_empty()
            || file.key.path() != target.key.path()
        {
            return Err("TypeScript returned an unapplicable implementation edit".into());
        }
        let mut fix = Fix::default();
        let preceding = result.names.len();
        for change in &file.changes {
            if change.range.start < class.body_start || change.range.end > class.body_end {
                fix.supporting.push(change.clone());
                continue;
            }
            if !change.range.is_empty() {
                return Err("TypeScript would replace part of the existing class".into());
            }
            let members = split(change.text(), &mut result.names, preceding)?;
            fix.insertions.push(Insertion {
                change: change.clone(),
                members,
            });
        }
        result.fixes.push(fix);
    }
    Ok(result)
}

fn split(
    text: &str,
    names: &mut Vec<String>,
    preceding: usize,
) -> Result<Vec<(Option<usize>, Range<usize>)>, String> {
    const PREFIX: &str = "class Implementation {";
    let buffer = Buffer::new(&format!("{PREFIX}{text}\n}}"));
    let syntax = SyntaxState::new(language_for_path("implementation.ts").unwrap(), &buffer)
        .map_err(|error| error.to_string())?;
    let class = class_at(&syntax.snapshot(), &buffer, 0)
        .filter(|_| !syntax.tree().root_node().has_error())
        .ok_or("TypeScript returned invalid class members")?;
    Ok(class
        .members
        .into_iter()
        .map(|member| {
            let range = member.range.start - PREFIX.len()..member.range.end - PREFIX.len();
            let label = member.name.map_or_else(
                || {
                    text[range.clone()]
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .trim()
                        .to_owned()
                },
                |name| name.text,
            );
            let index = names
                .iter()
                .position(|name| *name == label)
                .unwrap_or_else(|| {
                    names.push(label);
                    names.len() - 1
                });
            ((index >= preceding).then_some(index), range)
        })
        .collect())
}

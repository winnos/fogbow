use tempest_emmet::{EmmetError, Expansion, Options, Syntax, expand};

#[path = "emmet/css.rs"]
mod css;
#[path = "emmet/extract.rs"]
mod extract;
#[path = "emmet/html.rs"]
mod html;
#[path = "emmet/invalid.rs"]
mod invalid;
#[path = "emmet/jsx.rs"]
mod jsx;
#[path = "emmet/limits.rs"]
mod limits;
#[path = "emmet/parse.rs"]
mod parse;

fn expand_as(abbreviation: &str, syntax: Syntax) -> Result<Expansion, EmmetError> {
    expand(
        abbreviation,
        &Options {
            syntax,
            indent: "  ",
        },
    )
}

fn html(abbreviation: &str) -> Expansion {
    expand_as(abbreviation, Syntax::Html).unwrap()
}

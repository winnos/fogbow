# Emmet

`tempest-emmet` is Tempest's original Rust implementation of HTML, JSX/TSX
and CSS abbreviation expansion.
Expansion runs in memory with no filesystem access, network access or folder
trust requirement. [Public exports](../crates/tempest-emmet/src/lib.rs)

## In the editor

Type an abbreviation and press Tab. Tempest handles linked HTML tag editing,
completion and the current snippet first, then tries Emmet, then skips an
auto-inserted closer or indents. With marked IME text, Tab commits the mark.
An expansion is one Undo step. The caret starts at the first edit point,
and Tab and Shift+Tab move through the snippet.

| File | Where Tab expands |
|---|---|
| HTML | Text outside tags, attributes, comments, scripts and styles. |
| CSS, SCSS, Less | At a declaration start inside a rule. `m10` inserts `margin: 10px;`. |
| JSX, TSX | In JSX children, an entire parenthesized expression or a standalone statement starting a line. The head must be a known lowercase HTML tag, `.` or `#`. A declared binding with that name keeps its usual Tab behavior. Common variable names such as `data`, `form` and `object` require JSX children or parentheses. |

Tab skips strings, templates, comments and imports in JSX and TSX.
The **Web Languages** settings page has **Enable Emmet** (`emmet.enabled`)
and **Expand Emmet with Tab in JSX and TSX** (`emmet.jsx`). Both default to on.

Choose **Expand Emmet Abbreviation** in the Command Palette to expand in
any supported file with Emmet enabled. The action bypasses the Tab context
checks and `emmet.jsx`, and it shows a notice for invalid abbreviations.
Expansions larger than 15 KiB are skipped.

## Markup abbreviations

| Syntax | Meaning |
|---|---|
| `>` | Nest the next element as a child. |
| `+` | Add a sibling. |
| `^` | Climb one level for the next element. Repeat `^` to climb further. |
| `(…)`, `*N` | Group nodes and repeat a node or group a positive number of times. |
| `#id`, `.class` | Set an ID and add classes. |
| `[attr=value]`, `[attr]` | Set attributes. Values can be quoted or unquoted. An empty value gives an edit point. |
| `{text}` | Insert literal text, on its own or within an element. |
| `$`, `$$`, `$$$` | Number repetitions from 1. The number of dollar signs sets the minimum digit width. |
| `$@N`, `$@-`, `$@-N` | Start at `N`, count down to 1, or count down to `N`, respectively. |

Explicit tag names start with a letter, including when they use numbering.
Omitted tags default to `div`. Under `ul` or `ol` they become `li`, under
`table`, `thead`, `tbody` or `tfoot` they become `tr`, and under `tr` they
become `td`. `select` and `optgroup` use `option`. The inline parents `span`,
`a`, `em`, `strong`, `b`, `i`, `code`, `label` and `small` use `span`.
For example, `tr.row$*3` produces rows with classes `row1`, `row2` and `row3`.

| Tag | Default attributes |
|---|---|
| `a` | `href` |
| `img` | `src`, `alt` |
| `link` | `rel="stylesheet"`, `href` |
| `input` | `type="text"` |
| `label` | `for` |
| `form` | `action` |
| `script`, `iframe` | `src` |
| `option` | `value` |

Explicit values override defaults. Defaults without a value and empty
non-void elements get tab stops. JSX uses `className` and `htmlFor` in place
of `class` and `for` and self-closes void elements. In JSX, `div.foo` produces
`<div className="foo"></div>` with the first tab stop inside the element.
[Markup renderer](../crates/tempest-emmet/src/markup.rs)

## CSS abbreviations

| Property abbreviations | Expansion |
|---|---|
| `m`, `mt`, `mr`, `mb`, `ml` | `margin` and its `-top`, `-right`, `-bottom`, `-left` sides |
| `p`, `pt`, `pr`, `pb`, `pl` | `padding` and its `-top`, `-right`, `-bottom`, `-left` sides |
| `w`, `h`, `maw`, `mah`, `miw`, `mih` | `width`, `height`, `max-width`, `max-height`, `min-width`, `min-height` |
| `t`, `r`, `b`, `l` | `top`, `right`, `bottom`, `left` |
| `fz`, `fw`, `lh` | `font-size`, `font-weight`, `line-height` |
| `c`, `bg`, `bgc`, `bd`, `bdrs` | `color`, `background`, `background-color`, `border`, `border-radius` |
| `op`, `z`, `d`, `pos`, `fl`, `ov` | `opacity`, `z-index`, `display`, `position`, `float`, `overflow` |
| `ta`, `td`, `gap`, `fx` | `text-align`, `text-decoration`, `gap`, `flex` |

| Keyword abbreviations | Expansion |
|---|---|
| `df`, `db`, `dib`, `dn`, `dg` | `display` set to `flex`, `block`, `inline-block`, `none`, `grid` |
| `posa`, `posr`, `posf`, `poss` | `position` set to `absolute`, `relative`, `fixed`, `sticky` |
| `tac`, `tal`, `tar` | `text-align` set to `center`, `left`, `right` |
| `fwb`, `ovh` | `font-weight: bold`, `overflow: hidden` |

`m10` expands to `margin: 10px;`. Integers default to `px`, decimals to `em`,
and line height, opacity, z-index, font weight and flex default to unitless.
Explicit units include `px`, `em`, `rem`, `ex` and `%`. The shortcuts `e`, `r`,
`x` and `p` stand for `em`, `rem`, `ex` and `%`. The value `a` expands to `auto`.
The properties `color`, `background`, `background-color`, `border` and
`text-decoration` accept hex colours of one, three or six digits. A single
digit is repeated three times. Use `-` between values, `+` between declarations and a trailing
`!` for `!important`. A bare property abbreviation gives its value a tab stop.
[CSS tables and renderer](../crates/tempest-emmet/src/css.rs)

## Expansion and limits

`expand` returns a snippet with numbered `${1}`-style placeholders, plain
text and byte offsets for the tab stops. Invalid input returns `EmmetError`
with a byte offset. The snippet, including escapes and placeholders, is
limited to 15 KiB (15,360 bytes). Larger expansions return `TooLarge`.
[Snippet builder](../crates/tempest-emmet/src/snippet.rs)

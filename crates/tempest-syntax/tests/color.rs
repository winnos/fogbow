use tempest_syntax::{
    SyntaxState,
    color::{Rgba, parse, parse_script, scan, write},
    language_for_path,
};
use tempest_text::Buffer;

#[test]
fn parses_hex_functions_and_named_colors() {
    for (literal, expected) in [
        ("#369", [51, 102, 153, 255]),
        ("#3698", [51, 102, 153, 136]),
        ("#1a2B3c", [26, 43, 60, 255]),
        ("#1a2B3c00", [26, 43, 60, 0]),
        ("rgb(255, 0, 128)", [255, 0, 128, 255]),
        ("rgba(100%, 0%, 50%, .5)", [255, 0, 128, 128]),
        ("RGB(255 0% 128 / 25%)", [255, 0, 128, 64]),
        ("rgba(300 -5 128/50%)", [255, 0, 128, 128]),
        ("hsl(120, 100%, 50%)", [0, 255, 0, 255]),
        ("hsl(-120deg 100% 50% / 25%)", [0, 0, 255, 64]),
        ("HSLA(480DEG, 100%, 50%, 1)", [0, 255, 0, 255]),
        ("rebeccapurple", [102, 51, 153, 255]),
        ("DarkSlateGrey", [47, 79, 79, 255]),
        ("transparent", [0, 0, 0, 0]),
    ] {
        assert_eq!(parse(literal).unwrap().to_bytes(), expected, "{literal}");
    }
}

#[test]
fn refuses_invalid_dynamic_and_unsupported_colors() {
    for literal in [
        "#12",
        "#12345",
        "#1234567",
        "#123456789",
        "#abcdeg",
        "x#fff",
        "rgb(0, 0,)",
        "rgb(0 0 0 .5)",
        "rgb(0, 0 0, 1)",
        "rgb(0%, 2, 3)",
        "rgb(NaN 0 0)",
        "rgb(0 0 0 / 1 / 2)",
        "rgb(0deg, 0deg, 0deg)",
        "hsl(120tur 100% 50%)",
        "hsl(120 1 50%)",
        "hsl(120 10% 50% / 2deg)",
        "hsl(120 100% 50%) text",
        "var(--x)",
        "$x",
        "currentColor",
        "hwb(0 0% 0%)",
        "lab(0% 0 0)",
        "lch(0% 0 0)",
        "oklch(0% 0 0)",
        "color(srgb 0 0 0)",
    ] {
        assert_eq!(parse(literal), None, "{literal}");
    }
    for literal in ["red", "transparent", "1px solid #fff", " #fff ", "`#fff`"] {
        assert_eq!(parse_script(literal), None, "{literal}");
    }
}

#[test]
fn writes_the_original_notation_and_upgrades_when_needed() {
    for (original, replacement, expected) in [
        ("#ABC", "#DDEEFF", "#DEF"),
        ("#ABC", "#abcdef", "#ABCDEF"),
        ("#ABC", "#abcdef80", "#ABCDEF80"),
        ("#ABCD", "#1133ff00", "#13F0"),
        ("#abcd", "#11224480", "#11224480"),
        ("#112233", "#abcdef", "#abcdef"),
        ("#112233", "#abcdef80", "#abcdef80"),
        ("#11223380", "#abcdef", "#abcdefff"),
        ("#aBc", "#ddeeff", "#dEf"),
        (
            "RGB(0, 0, 0)",
            "rgb(0 0 255 / .5)",
            "RGBA(0, 0, 255, 0.500)",
        ),
        ("rgb(0 0 0)", "rgb(0 0 255 / .5)", "rgb(0 0 255 / 0.500)"),
        ("rgba(0, 0, 0, 0.25)", "#ff0000", "rgba(255, 0, 0, 1.00)"),
        (
            "rgb(0.0% 0% 0% / 20.0%)",
            "rgb(25% 0% 100% / .5)",
            "rgb(25.0% 0% 100% / 50.0%)",
        ),
        ("hsl(0 100% 50%)", "#00ff00", "hsl(120 100% 50%)"),
        (
            "hsl(0, 0%, 0%)",
            "rgba(0, 0, 255, 0.5)",
            "hsla(240, 100%, 50%, 0.500)",
        ),
        (
            "HSLA(10.0DEG, 0.0%, 0.0%, 10%)",
            "#0000ff80",
            "HSLA(240.0DEG, 100.0%, 50.0%, 50%)",
        ),
        ("ReD", "#ff0000", "ReD"),
        ("red", "#ff000080", "#ff000080"),
        ("transparent", "#0000ff80", "#0000ff80"),
        ("transparent", "#112233", "#112233ff"),
    ] {
        let chosen = parse(replacement).unwrap();
        assert_eq!(
            write(original, chosen).as_deref(),
            Some(expected),
            "{original}"
        );
    }
    assert_eq!(write("invalid", Rgba::from_bytes([0; 4])), None);
}

#[test]
fn scans_declaration_values_in_each_stylesheet_dialect() {
    let body = r##"
#aaa, .red {
  /* color: #eee; */
  color: #1234;
  border: 1px solid RGB(0 30 90/50%);
  background: linear-gradient(red, #00FF0080);
  box-shadow: 1px 6px hsl(180deg
    50% 30%);
  outline-color: hsla(30, 100%, 50%, .4);
  animation: red 2s;
  fill: var(--color, tan);
  stroke: lab(30% 0 0);
  background-image: url(#abc);
  --string: "#222";
  --invalid: #abcde #123456789 #abcdxyz;
  --empty: transparent
}
"##;
    for (extension, prefix) in [
        ("css", ""),
        ("scss", "$color: #fff;\n"),
        ("less", "@color: #fff;\n"),
    ] {
        let source = format!("{prefix}{body}");
        let buffer = Buffer::new(&source);
        let language = language_for_path(format!("theme.{extension}")).unwrap();
        let syntax = SyntaxState::new(language, &buffer).unwrap();
        let found = scan(
            &syntax.snapshot(),
            &buffer,
            language.id,
            0..buffer.len_bytes(),
        );
        let actual: Vec<_> = found
            .iter()
            .map(|item| &source[item.range.clone()])
            .collect();
        let mut expected = vec![
            "#1234",
            "RGB(0 30 90/50%)",
            "red",
            "#00FF0080",
            "hsl(180deg\n    50% 30%)",
            "hsla(30, 100%, 50%, .4)",
            "red",
            "transparent",
        ];
        if !prefix.is_empty() {
            expected.insert(0, "#fff");
        }
        assert_eq!(
            actual,
            expected,
            "{extension}: {}",
            syntax.tree().root_node().to_sexp()
        );
        let window = source.find("linear-gradient").unwrap()..source.find("box-shadow").unwrap();
        assert_eq!(
            scan(&syntax.snapshot(), &buffer, language.id, window),
            found[expected.iter().position(|text| *text == "red").unwrap()..][..2]
        );
    }
}

#[test]
fn scans_only_unambiguous_whole_script_literals() {
    let source = r##"
const palette = ["#fff", 'rgb(10 20 30)', `hsla(60, 100%, 50%, .5)`];
const ordinary = ["red", "transparent", "1px solid #fff", `#a${x}bc`, "#66\x39"];
// "#123"
"##;
    for extension in ["ts", "tsx", "js", "jsx"] {
        let buffer = Buffer::new(source);
        let language = language_for_path(format!("palette.{extension}")).unwrap();
        let syntax = SyntaxState::new(language, &buffer).unwrap();
        let literals = scan(
            &syntax.snapshot(),
            &buffer,
            language.id,
            0..buffer.len_bytes(),
        );
        assert_eq!(
            literals
                .into_iter()
                .map(|item| &source[item.range])
                .collect::<Vec<_>>(),
            ["#fff", "rgb(10 20 30)", "hsla(60, 100%, 50%, .5)"],
            "{extension}",
        );
    }
}

#[test]
fn hsl_angle_units_parse_and_round_trip() {
    for (literal, expected, replacement) in [
        (
            "hsl(0.50turn 100% 50%)",
            [0, 255, 255, 255],
            "hsl(0.00turn 100% 50%)",
        ),
        (
            "hsl(-200grad 100% 50%)",
            [0, 255, 255, 255],
            "hsl(0grad 100% 50%)",
        ),
        (
            "HSL(3.14159265RAD 100% 50%)",
            [0, 255, 255, 255],
            "HSL(0.00000000RAD 100% 50%)",
        ),
    ] {
        assert_eq!(
            parse(literal).map(Rgba::to_bytes),
            Some(expected),
            "{literal}"
        );
        assert_eq!(
            write(literal, parse("red").unwrap()).as_deref(),
            Some(replacement)
        );
    }
}

#[test]
fn named_color_edits_keep_exact_names() {
    assert_eq!(
        write("red", parse("blue").unwrap()).as_deref(),
        Some("blue")
    );
    assert_eq!(
        write("blue", parse("transparent").unwrap()).as_deref(),
        Some("transparent")
    );
    assert_eq!(
        write("blue", parse("#112233").unwrap()).as_deref(),
        Some("#112233")
    );
    let near_blue = Rgba {
        red: 0.0001,
        ..parse("blue").unwrap()
    };
    assert_eq!(write("red", near_blue).as_deref(), Some("#0000ff"));
}

#[test]
fn hsl_writes_preserve_the_picked_hue_with_coarse_angle_units() {
    let blue = parse("blue").unwrap();
    for (literal, unit) in [
        ("hsl(0turn 100% 50%)", "turn"),
        ("hsl(0.5turn 100% 50%)", "turn"),
        ("hsl(1RAD 100% 50%)", "RAD"),
    ] {
        let written = write(literal, blue).unwrap();
        assert!(written.contains(unit), "{written}");
        assert_eq!(
            parse(&written).map(Rgba::to_bytes),
            Some(blue.to_bytes()),
            "{literal} became {written}"
        );
    }
}

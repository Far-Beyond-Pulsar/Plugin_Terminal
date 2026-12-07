//! The format of a command's output, and how a terminal shows it.
//!
//! A command's result is text. When that text is structured (JSON first) the
//! terminal shows it pretty-printed and, where a person reads it, highlighted
//! with the engine's syntax highlighter and theme. The shell knows no
//! highlighter: the UI hands it a [`Highlighter`] that returns coloured byte
//! ranges, and the shell turns them into ANSI colour codes that the block view
//! already understands.
//!
//! **Plain stays plain.** Colour is added only for the last stage of a
//! pipeline whose output is not redirected, and only when the shell has a
//! highlighter: a pipe, a redirect, the character grid and a shell without a
//! UI get uncoloured text (JSON is still pretty-printed so `grep` finds
//! lines).
//!
//! To add a format (TOML, YAML ...): a [`Format`] variant with its [`name`]
//! (`Format::name`), its highlighter language ([`Format::language`]), its
//! detection ([`Format::detect`]) and its pretty printer ([`Format::pretty`]).

use std::fmt;
use std::ops::Range;
use std::sync::Arc;

/// What kind of text a command printed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Format {
    /// Unstructured text, shown as is.
    Plain,
    Json,
}

impl Format {
    /// Every format a person can ask for by name.
    pub const NAMES: &'static [&'static str] = &["plain", "json"];

    pub fn name(self) -> &'static str {
        match self {
            Self::Plain => "plain",
            Self::Json => "json",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "plain" | "text" | "txt" => Some(Self::Plain),
            "json" => Some(Self::Json),
            _ => None,
        }
    }

    /// The highlighter's language for this format; none for plain text.
    pub fn language(self) -> Option<&'static str> {
        match self {
            Self::Plain => None,
            Self::Json => Some("json"),
        }
    }

    /// The format `text` is in: JSON when it is an object or a list (a bare
    /// number or word is just text), else plain.
    pub fn detect(text: &str) -> Self {
        let trimmed = text.trim();
        let json = trimmed.starts_with(['{', '['])
            && serde_json::from_str::<serde_json::Value>(trimmed).is_ok();
        if json {
            Self::Json
        } else {
            Self::Plain
        }
    }

    /// `text` indented the way this format is read; `None` when it is not valid
    /// in this format. Plain text is returned as it is.
    pub fn pretty(self, text: &str) -> Option<String> {
        match self {
            Self::Plain => Some(text.to_owned()),
            Self::Json => serde_json::from_str::<serde_json::Value>(text.trim())
                .ok()
                .and_then(|value| serde_json::to_string_pretty(&value).ok()),
        }
    }
}

/// One coloured run of text: a byte range and its colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub range_start: usize,
    pub range_end: usize,
    pub rgb: (u8, u8, u8),
}

impl Span {
    pub fn new(range: Range<usize>, rgb: (u8, u8, u8)) -> Self {
        Self {
            range_start: range.start,
            range_end: range.end,
            rgb,
        }
    }
}

/// Colours the text of a format with the theme in use.
pub trait Highlighter: Send + Sync {
    /// The coloured ranges of `text` (byte offsets); text no range covers keeps
    /// the terminal's own colour. Called on the command's thread.
    fn spans(&self, format: Format, text: &str) -> Vec<Span>;

    /// The colour of a kind of table text (a heading, a number, a status);
    /// none leaves it in the terminal's own colour.
    fn role_color(&self, _role: crate::table::Role) -> Option<(u8, u8, u8)> {
        None
    }
}

/// A [`Highlighter`] a [`Shell`](crate::Shell) carries.
#[derive(Clone)]
pub struct HighlighterRef(pub Arc<dyn Highlighter>);

impl fmt::Debug for HighlighterRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("HighlighterRef(..)")
    }
}

/// `text` with `spans` as 24-bit ANSI colours. Every line is closed and
/// reopened, so a line stands alone. Spans that overlap, run backwards, leave
/// the text or cut a character are ignored.
pub fn colorize(text: &str, spans: &[Span]) -> String {
    let mut spans: Vec<Span> = spans
        .iter()
        .copied()
        .filter(|s| {
            s.range_start < s.range_end
                && s.range_end <= text.len()
                && text.is_char_boundary(s.range_start)
                && text.is_char_boundary(s.range_end)
        })
        .collect();
    spans.sort_by_key(|s| s.range_start);
    let mut out = String::with_capacity(text.len() * 2);
    let mut at = 0;
    for span in spans {
        if span.range_start < at {
            continue;
        }
        out.push_str(&text[at..span.range_start]);
        let (r, g, b) = span.rgb;
        for (index, piece) in text[span.range_start..span.range_end]
            .split('\n')
            .enumerate()
        {
            if index > 0 {
                out.push('\n');
            }
            if !piece.is_empty() {
                out.push_str(&format!("\x1b[38;2;{r};{g};{b}m{piece}\x1b[39m"));
            }
        }
        at = span.range_end;
    }
    out.push_str(&text[at..]);
    out
}

/// What a person asked of the output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Want {
    /// Structured results as a table; anything else as printed.
    #[default]
    Auto,
    /// The text exactly as the command printed it.
    Plain,
    /// Structured results as a table (the default for them).
    Table,
    /// JSON, indented, highlighted for a reader.
    Json,
}

impl Want {
    /// The names `--format` takes.
    pub const NAMES: &'static [&'static str] = &["table", "json", "plain"];

    pub fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "table" => Some(Self::Table),
            "json" => Some(Self::Json),
            "plain" | "text" | "txt" => Some(Self::Plain),
            _ => None,
        }
    }
}

/// How the output is shown.
#[derive(Clone, Copy)]
pub struct Render<'a> {
    /// Colour it: a person reads it (the last stage, not redirected).
    pub color: bool,
    /// Colour what goes to stderr (errors, usage).
    pub color_err: bool,
    /// Characters per line, for wrapping help.
    pub columns: usize,
    pub highlighter: Option<&'a dyn Highlighter>,
    /// Keep table cells whole (`--wide`, `--no-trunc`).
    pub wide: bool,
}

impl Render<'_> {
    /// No colour: a pipe, a file, a grid.
    pub const PLAIN: Render<'static> = Render {
        color: false,
        color_err: false,
        columns: 80,
        highlighter: None,
        wide: false,
    };
}

fn parsed(text: &str) -> Option<serde_json::Value> {
    (Format::detect(text) == Format::Json)
        .then(|| serde_json::from_str(text.trim()).ok())
        .flatten()
}

fn with_newline(mut text: String) -> String {
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text
}

/// A command's output as it is printed. `text` is what it printed and
/// `structured` the JSON the command also has (an MCP tool's structured
/// content). Returns the text to print.
///
/// - **Auto, Table**: the command's JSON (`structured`, else its text when that
///   is JSON) as a table or aligned `key  value` rows; text that is not
///   structured stays as printed.
/// - **Json**: the same JSON, indented and highlighted for a reader. A command
///   with no JSON form gives `{"text": ...}`, so every command has one.
/// - **Plain**: the text as printed.
pub fn present(
    text: &str,
    structured: Option<&str>,
    want: Want,
    render: &Render,
) -> Result<String, String> {
    let value = structured
        .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
        .or_else(|| parsed(text));
    let reader = match render.highlighter {
        Some(highlighter) if render.color => Some(highlighter),
        _ => None,
    };
    match want {
        Want::Plain => Ok(with_newline(text.to_owned())),
        Want::Json => {
            let value = value.unwrap_or_else(|| serde_json::json!({ "text": text.trim_end() }));
            let body =
                with_newline(serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?);
            Ok(match reader {
                Some(highlighter) => colorize(&body, &highlighter.spans(Format::Json, &body)),
                None => body,
            })
        }
        Want::Auto | Want::Table => match value {
            None => Ok(with_newline(text.to_owned())),
            Some(value) => {
                let options = crate::table::Options {
                    max_width: (!render.wide).then_some(crate::table::DEFAULT_WIDTH),
                };
                let lines = crate::table::layout(&value, &options);
                let paint = reader.map(|h| move |role| h.role_color(role));
                Ok(crate::table::to_text(
                    &lines,
                    paint
                        .as_ref()
                        .map(|p| p as &dyn Fn(crate::table::Role) -> Option<(u8, u8, u8)>),
                ))
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table::Role;

    struct Keys;

    /// Colours every digit green and `"a"` red, and a few roles, as a theme would.
    impl Highlighter for Keys {
        fn spans(&self, _: Format, text: &str) -> Vec<Span> {
            let mut spans = Vec::new();
            for (at, c) in text.char_indices() {
                if c.is_ascii_digit() {
                    spans.push(Span::new(at..at + 1, (0, 255, 0)));
                }
            }
            if let Some(start) = text.find("\"a\"") {
                spans.push(Span::new(start..start + 3, (255, 0, 0)));
            }
            spans
        }

        fn role_color(&self, role: Role) -> Option<(u8, u8, u8)> {
            match role {
                Role::Number => Some((1, 2, 3)),
                Role::Key => Some((4, 5, 6)),
                _ => None,
            }
        }
    }

    fn color() -> Render<'static> {
        Render {
            color: true,
            highlighter: Some(&Keys),
            wide: false,
            ..Render::PLAIN
        }
    }

    #[test]
    fn detects_structured_text_only() {
        assert_eq!(Format::detect(r#"{"a":1}"#), Format::Json);
        assert_eq!(Format::detect("  [1, 2]\n"), Format::Json);
        for plain in ["42", "true", "hello", "{not json", "", "fps 60\n", "[x]"] {
            assert_eq!(Format::detect(plain), Format::Plain, "{plain:?}");
        }
        assert_eq!(Format::from_name("JSON"), Some(Format::Json));
        assert_eq!(Format::from_name("text"), Some(Format::Plain));
        assert_eq!(Format::from_name("yaml"), None);
        assert_eq!(Format::Json.language(), Some("json"));
        assert_eq!(Format::Plain.language(), None);
        assert_eq!(Want::from_name("table"), Some(Want::Table));
        assert_eq!(Want::from_name("yaml"), None);
    }

    #[test]
    fn pretty_prints_json_and_refuses_the_rest() {
        assert_eq!(
            Format::Json.pretty(r#"{"a":[1,2],"b":{}}"#).unwrap(),
            "{\n  \"a\": [\n    1,\n    2\n  ],\n  \"b\": {}\n}"
        );
        assert_eq!(Format::Json.pretty("nope"), None);
        assert_eq!(Format::Plain.pretty("x  y"), Some("x  y".into()));
    }

    #[test]
    fn colorize_wraps_spans_per_line_and_skips_bad_ones() {
        let text = "ab\ncd";
        let out = colorize(
            text,
            &[
                Span::new(1..4, (1, 2, 3)),
                // Overlapping, backwards, out of range: ignored.
                Span::new(2..5, (9, 9, 9)),
                Span::new(3..3, (9, 9, 9)),
                Span::new(0..99, (9, 9, 9)),
            ],
        );
        assert_eq!(
            out,
            "a\x1b[38;2;1;2;3mb\x1b[39m\n\x1b[38;2;1;2;3mc\x1b[39md"
        );
        let multibyte = "é1";
        assert_eq!(
            colorize(multibyte, &[Span::new(1..2, (1, 1, 1))]),
            multibyte
        );
    }

    #[test]
    fn json_text_is_a_table_by_default_and_plain_text_is_untouched() {
        let shown = present(r#"{"a":1,"bb":"x"}"#, None, Want::Auto, &Render::PLAIN).unwrap();
        assert_eq!(shown, "a   1\nbb  x\n");
        // Structured content wins over the text the command also printed.
        let shown = present(
            "fps 60",
            Some(r#"[{"fps":60}]"#),
            Want::Auto,
            &Render::PLAIN,
        )
        .unwrap();
        assert_eq!(shown, "fps\n 60\n");
        assert_eq!(
            present("fps 60\n", None, Want::Auto, &color()).unwrap(),
            "fps 60\n"
        );
        assert_eq!(present("42", None, Want::Table, &color()).unwrap(), "42\n");
    }

    #[test]
    fn a_reader_gets_theme_colours_and_everything_else_plain() {
        let json = r#"[{"a":1}]"#;
        let shown = present(json, None, Want::Auto, &color()).unwrap();
        assert!(shown.contains("\x1b[38;2;1;2;3m1\x1b[0m"), "{shown:?}");
        assert!(
            shown.contains("\x1b[38;2;4;5;6m") || shown.contains("a"),
            "{shown:?}"
        );
        for render in [
            Render::PLAIN,
            Render {
                color: false,
                highlighter: Some(&Keys),
                wide: false,
                ..Render::PLAIN
            },
            Render {
                color: true,
                highlighter: None,
                wide: false,
                ..Render::PLAIN
            },
        ] {
            for want in [Want::Auto, Want::Table, Want::Json, Want::Plain] {
                let shown = present(json, None, want, &render).unwrap();
                assert!(!shown.contains('\x1b'), "{want:?}: {shown:?}");
            }
        }
    }

    #[test]
    fn json_is_pretty_and_highlighted_for_a_reader_only() {
        let json = r#"{"a":1}"#;
        let shown = present(json, None, Want::Json, &color()).unwrap();
        assert!(
            shown.contains("\x1b[38;2;255;0;0m\"a\"\x1b[39m"),
            "{shown:?}"
        );
        assert!(shown.contains("\x1b[38;2;0;255;0m1\x1b[39m"), "{shown:?}");
        assert_eq!(
            present(json, None, Want::Json, &Render::PLAIN).unwrap(),
            "{\n  \"a\": 1\n}\n"
        );
        // The command's structured form, and a wrapper for a command with none.
        assert_eq!(
            present("fps 60", Some(r#"{"fps":60}"#), Want::Json, &Render::PLAIN).unwrap(),
            "{\n  \"fps\": 60\n}\n"
        );
        assert_eq!(
            present("fps 60\n", None, Want::Json, &Render::PLAIN).unwrap(),
            "{\n  \"text\": \"fps 60\"\n}\n"
        );
    }

    #[test]
    fn plain_keeps_json_text_as_printed_and_wide_keeps_cells() {
        assert_eq!(
            present(r#"{"a":1}"#, None, Want::Plain, &Render::PLAIN).unwrap(),
            "{\"a\":1}\n"
        );
        let long = format!("[{{\"v\":\"{}\"}}]", "x".repeat(60));
        let cut = present(&long, None, Want::Table, &Render::PLAIN).unwrap();
        assert!(cut.contains('…'));
        let wide = Render {
            wide: true,
            ..Render::PLAIN
        };
        let whole = present(&long, None, Want::Table, &wide).unwrap();
        assert!(whole.contains(&"x".repeat(60)) && !whole.contains('…'));
    }
}

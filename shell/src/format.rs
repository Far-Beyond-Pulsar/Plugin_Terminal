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

/// What a person asked of the output format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    /// Whatever the text is.
    Auto,
    /// This format, or an error when the output is not in it.
    Format(Format),
}

/// How the output is shown.
#[derive(Clone, Copy)]
pub struct Render<'a> {
    /// Colour it: a person reads it (the last stage, not redirected).
    pub color: bool,
    pub highlighter: Option<&'a dyn Highlighter>,
}

impl Render<'_> {
    /// No colour: a pipe, a file, a grid.
    pub const PLAIN: Render<'static> = Render {
        color: false,
        highlighter: None,
    };
}

/// A command's output as it is printed: `text` is what it printed and
/// `structured` the JSON the command also has (an MCP tool's structured
/// content). Returns the text to print.
pub fn present(
    text: &str,
    structured: Option<&str>,
    want: Want,
    render: &Render,
) -> Result<String, String> {
    let (format, body) = match want {
        Want::Format(Format::Plain) => (Format::Plain, text.to_owned()),
        Want::Format(format) => {
            let source = structured
                .filter(|s| format.pretty(s).is_some())
                .or(Some(text).filter(|t| format.pretty(t).is_some()))
                .ok_or_else(|| format!("the output is not {}", format.name()))?;
            (format, format.pretty(source).unwrap_or_default())
        }
        Want::Auto => match Format::detect(text) {
            Format::Plain => (Format::Plain, text.to_owned()),
            format => (
                format,
                format.pretty(text).unwrap_or_else(|| text.to_owned()),
            ),
        },
    };
    let mut body = body;
    if !body.ends_with('\n') {
        body.push('\n');
    }
    match render.highlighter {
        Some(highlighter) if render.color && format != Format::Plain => {
            Ok(colorize(&body, &highlighter.spans(format, &body)))
        }
        _ => Ok(body),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Keys;

    /// Colours every `"key"` red and every number green, the way a theme would.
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
    fn highlighted_only_for_a_reader_and_plain_otherwise() {
        let json = r#"{"a":1}"#;
        let color = Render {
            color: true,
            highlighter: Some(&Keys),
        };
        let shown = present(json, None, Want::Auto, &color).unwrap();
        assert!(
            shown.contains("\x1b[38;2;255;0;0m\"a\"\x1b[39m"),
            "{shown:?}"
        );
        assert!(shown.contains("\x1b[38;2;0;255;0m1\x1b[39m"), "{shown:?}");
        // Piped, redirected, a grid or no highlighter: no escape at all.
        for render in [
            Render::PLAIN,
            Render {
                color: false,
                highlighter: Some(&Keys),
            },
            Render {
                color: true,
                highlighter: None,
            },
        ] {
            let shown = present(json, None, Want::Auto, &render).unwrap();
            assert_eq!(shown, "{\n  \"a\": 1\n}\n");
            assert!(!shown.contains('\x1b'));
        }
        // Plain text is never coloured.
        assert_eq!(
            present("fps 60", None, Want::Auto, &color).unwrap(),
            "fps 60\n"
        );
    }

    #[test]
    fn explicit_format_uses_structured_content_or_fails() {
        let json = Want::Format(Format::Json);
        assert_eq!(
            present("fps 60", Some(r#"{"fps":60}"#), json, &Render::PLAIN).unwrap(),
            "{\n  \"fps\": 60\n}\n"
        );
        assert_eq!(
            present(r#"{"a":1}"#, None, json, &Render::PLAIN).unwrap(),
            "{\n  \"a\": 1\n}\n"
        );
        assert_eq!(
            present("fps 60", None, json, &Render::PLAIN),
            Err("the output is not json".into())
        );
        // `plain` leaves JSON text exactly as the command printed it.
        assert_eq!(
            present(
                r#"{"a":1}"#,
                None,
                Want::Format(Format::Plain),
                &Render::PLAIN
            )
            .unwrap(),
            "{\"a\":1}\n"
        );
    }
}

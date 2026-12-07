//! The colours of an engine command's structured output (JSON): the code
//! editor's syntax highlighter with the theme in use, turned into the colour
//! ranges the shell prints as ANSI. Nothing here parses anything itself.

use std::sync::Arc;

use pulsar_shell::{Format, Highlighter, HighlighterRef, Span};
use ui::highlighter::{highlight_text, HighlightTheme};

/// Highlights with a snapshot of the theme's syntax colours, so it can run on
/// the command's thread.
pub struct ThemeHighlighter {
    theme: Arc<HighlightTheme>,
}

/// A shell's highlighter for the theme `theme`.
pub fn highlighter(theme: Arc<HighlightTheme>) -> HighlighterRef {
    HighlighterRef(Arc::new(ThemeHighlighter { theme }))
}

fn channel(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

impl Highlighter for ThemeHighlighter {
    fn spans(&self, format: Format, text: &str) -> Vec<Span> {
        let Some(language) = format.language() else {
            return Vec::new();
        };
        highlight_text(language, text, &self.theme)
            .into_iter()
            .filter_map(|(range, style)| {
                let color = style.color?;
                // A gradient has no single colour.
                if color.tag != gpui::TextColorTag::Solid {
                    return None;
                }
                let color = gpui::Rgba::from(color.solid);
                Some(Span::new(
                    range,
                    (channel(color.r), channel(color.g), channel(color.b)),
                ))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_keys_and_numbers_get_the_themes_colours() {
        let text = "{\n  \"fps\": 60,\n  \"ok\": true\n}\n";
        let spans = ThemeHighlighter {
            theme: HighlightTheme::default_dark(),
        }
        .spans(Format::Json, text);
        assert!(!spans.is_empty(), "the json grammar gave no colours");
        let at = |needle: &str| text.find(needle).unwrap();
        let colour_of = |needle: &str| {
            let start = at(needle);
            spans
                .iter()
                .find(|s| s.range_start <= start && start < s.range_end)
                .map(|s| s.rgb)
        };
        // A key and a number are coloured, and not alike.
        assert!(colour_of("\"fps\"").is_some());
        assert!(colour_of("60").is_some());
        assert_ne!(colour_of("\"fps\""), colour_of("60"));
        // Plain text has no highlighter language.
        assert!(ThemeHighlighter {
            theme: HighlightTheme::default_dark()
        }
        .spans(Format::Plain, "x")
        .is_empty());
    }
}

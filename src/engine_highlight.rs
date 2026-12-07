//! The colours of an engine command's output: JSON with the code editor's
//! syntax highlighter and tables with the theme's colours (headings dim and
//! bold, field names and numbers as the editor colours a property and a
//! number, status words green, red or yellow). Nothing here parses anything
//! itself.

use std::sync::Arc;

use pulsar_shell::table::Role;
use pulsar_shell::{Format, Highlighter, HighlighterRef, Span};
use ui::highlighter::{highlight_text, HighlightTheme};
use ui::ActiveTheme as _;

type Rgb = (u8, u8, u8);

/// A snapshot of the theme's colours, so it can run on the command's thread.
pub struct ThemeHighlighter {
    theme: Arc<HighlightTheme>,
    roles: Vec<(Role, Rgb)>,
}

fn channel(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn rgb(color: gpui::Hsla) -> Rgb {
    let color = gpui::Rgba::from(color);
    (channel(color.r), channel(color.g), channel(color.b))
}

/// The solid colour of a syntax style, when the theme gives one.
fn syntax(theme: &HighlightTheme, name: &str) -> Option<Rgb> {
    let color = theme.style(name)?.color?;
    // A gradient has no single colour.
    (color.tag == gpui::TextColorTag::Solid).then(|| rgb(color.solid))
}

impl ThemeHighlighter {
    /// The colours of `theme` for the editor's syntax and the app's palette for
    /// status words.
    pub fn new(theme: Arc<HighlightTheme>, cx: &gpui::App) -> Self {
        let colors = cx.theme();
        let roles = vec![
            (Role::Header, rgb(colors.muted_foreground)),
            (Role::Null, rgb(colors.muted_foreground)),
            (
                Role::Key,
                syntax(&theme, "property").unwrap_or_else(|| rgb(colors.cyan)),
            ),
            (
                Role::Number,
                syntax(&theme, "number").unwrap_or_else(|| rgb(colors.blue)),
            ),
            (
                Role::Bool,
                syntax(&theme, "boolean").unwrap_or_else(|| rgb(colors.yellow)),
            ),
            (Role::Ok, rgb(colors.green)),
            (Role::Err, rgb(colors.red)),
            (Role::Warn, rgb(colors.yellow)),
            (
                Role::Command,
                syntax(&theme, "function")
                    .or_else(|| syntax(&theme, "keyword"))
                    .unwrap_or_else(|| rgb(colors.blue)),
            ),
            (
                Role::Option,
                syntax(&theme, "attribute").unwrap_or_else(|| rgb(colors.magenta)),
            ),
            (
                Role::Placeholder,
                syntax(&theme, "type").unwrap_or_else(|| rgb(colors.muted_foreground)),
            ),
            (Role::Muted, rgb(colors.muted_foreground)),
            (Role::Emphasis, rgb(colors.red)),
        ];
        Self { theme, roles }
    }
}

/// A shell's highlighter for `theme` and the app's colours.
pub fn highlighter(theme: Arc<HighlightTheme>, cx: &gpui::App) -> HighlighterRef {
    HighlighterRef(Arc::new(ThemeHighlighter::new(theme, cx)))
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
                (color.tag == gpui::TextColorTag::Solid)
                    .then(|| Span::new(range, rgb(color.solid)))
            })
            .collect()
    }

    fn role_color(&self, role: Role) -> Option<Rgb> {
        self.roles
            .iter()
            .find(|(known, _)| *known == role)
            .map(|(_, color)| *color)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dark() -> ThemeHighlighter {
        ThemeHighlighter {
            theme: HighlightTheme::default_dark(),
            roles: vec![(Role::Ok, (0, 255, 0))],
        }
    }

    #[test]
    fn json_keys_and_numbers_get_the_themes_colours() {
        let text = "{\n  \"fps\": 60,\n  \"ok\": true\n}\n";
        let spans = dark().spans(Format::Json, text);
        assert!(!spans.is_empty(), "the json grammar gave no colours");
        let colour_of = |needle: &str| {
            let start = text.find(needle).unwrap();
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
        assert!(dark().spans(Format::Plain, "x").is_empty());
    }

    #[test]
    fn roles_without_a_colour_stay_unpainted() {
        assert_eq!(dark().role_color(Role::Ok), Some((0, 255, 0)));
        assert_eq!(dark().role_color(Role::Err), None);
    }
}

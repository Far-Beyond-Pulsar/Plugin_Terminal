//! The terminal's editor settings: a person's own preferences, the same in
//! every project.

use plugin_editor_api::tracing;
use pulsar_config::{ConfigValue, FieldType, NamespaceSchema, SchemaEntry};

const FONT: &str = "font_family";
const FONT_SIZE: &str = "font_size";
const OUTPUT_LINES: &str = "output_lines";
const KEPT_COMMANDS: &str = "kept_commands";
const SCROLLBACK: &str = "scrollback_lines";

/// What the terminal reads.
#[derive(Clone, Debug, PartialEq)]
pub struct TerminalSettings {
    /// The fixed-width font to draw in; empty for the first installed of the
    /// terminal's own list.
    pub font_family: String,
    /// Its size in pixels.
    pub font_size: f32,
    /// The most lines kept of one command's output.
    pub output_lines: usize,
    /// The most commands whose output stays in the window.
    pub kept_commands: usize,
    /// The history lines of the character grid full-screen programs run on.
    pub scrollback_lines: usize,
}

impl Default for TerminalSettings {
    fn default() -> Self {
        Self {
            font_family: String::new(),
            font_size: 13.0,
            output_lines: 100_000,
            kept_commands: 200,
            scrollback_lines: 10_000,
        }
    }
}

impl TerminalSettings {
    /// A row's height at this font size (20 pixels at 13).
    pub fn row_height(&self) -> f32 {
        (self.font_size * 20.0 / 13.0).round()
    }

    /// The settings `value` holds, defaults where it has none.
    fn from_values(value: impl Fn(&str) -> Option<ConfigValue>) -> Self {
        let defaults = Self::default();
        let count = |key: &str, default: usize, (min, max): (usize, usize)| {
            value(key)
                .and_then(|v| v.as_int().ok())
                .map_or(default, |n| n.clamp(min as i64, max as i64) as usize)
        };
        Self {
            font_family: value(FONT)
                .and_then(|v| v.as_str().ok().map(|name| name.trim().to_owned()))
                .unwrap_or(defaults.font_family),
            font_size: value(FONT_SIZE)
                .and_then(|v| v.as_float().ok())
                .map_or(defaults.font_size, |size| size.clamp(8.0, 32.0) as f32),
            output_lines: count(OUTPUT_LINES, defaults.output_lines, OUTPUT_LINE_RANGE),
            kept_commands: count(KEPT_COMMANDS, defaults.kept_commands, KEPT_RANGE),
            scrollback_lines: count(SCROLLBACK, defaults.scrollback_lines, SCROLLBACK_RANGE),
        }
    }
}

const OUTPUT_LINE_RANGE: (usize, usize) = (1_000, 1_000_000);
const KEPT_RANGE: (usize, usize) = (1, 2_000);
const SCROLLBACK_RANGE: (usize, usize) = (0, 100_000);

fn number((min, max): (usize, usize), step: usize) -> FieldType {
    FieldType::NumberInput {
        min: Some(min as f64),
        max: Some(max as f64),
        step: Some(step as f64),
    }
}

pub(crate) fn schema() -> NamespaceSchema {
    let defaults = TerminalSettings::default();
    NamespaceSchema::new("Terminal", "The terminal window")
        .setting(
            FONT,
            SchemaEntry::new(
                "The fixed-width font to draw in. Empty: the first installed of JetBrains \
                 Mono, Cascadia Mono, Consolas, Menlo and DejaVu Sans Mono. A font with \
                 uneven widths misaligns columns",
                "",
            )
            .label("Font")
            .page("Appearance")
            .field_type(FieldType::TextInput {
                placeholder: Some("Automatic".into()),
                multiline: false,
            }),
        )
        .setting(
            FONT_SIZE,
            SchemaEntry::new("Text size in pixels", f64::from(defaults.font_size))
                .label("Font Size")
                .page("Appearance")
                .field_type(FieldType::Slider {
                    min: 8.0,
                    max: 32.0,
                    step: 1.0,
                }),
        )
        .setting(
            OUTPUT_LINES,
            SchemaEntry::new(
                "The most lines kept of one command's output; the oldest are dropped. Applies \
                 to commands run from then on",
                defaults.output_lines as i64,
            )
            .label("Lines per Command")
            .page("History")
            .field_type(number(OUTPUT_LINE_RANGE, 1_000)),
        )
        .setting(
            KEPT_COMMANDS,
            SchemaEntry::new(
                "The most commands whose output stays in the window; the oldest are removed \
                 as new ones run",
                defaults.kept_commands as i64,
            )
            .label("Commands Kept")
            .page("History")
            .field_type(number(KEPT_RANGE, 10)),
        )
        .setting(
            SCROLLBACK,
            SchemaEntry::new(
                "History lines of the character grid that full-screen programs run on. \
                 Applies to programs started from then on",
                defaults.scrollback_lines as i64,
            )
            .label("Full-Screen Scrollback")
            .page("History")
            .field_type(number(SCROLLBACK_RANGE, 1_000)),
        )
}

/// The person's terminal settings now (the defaults while the group is not
/// registered).
pub fn current() -> TerminalSettings {
    let Some(handle) = pulsar_settings::plugin::editor_handle(pulsar_plugins::origin!(), "") else {
        tracing::trace!("the terminal's settings are not registered");
        return TerminalSettings::default();
    };
    TerminalSettings::from_values(|key| handle.value(key))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pulsar_config::{ConfigManager, OwnerHandle};

    fn registered() -> (ConfigManager, OwnerHandle) {
        let config = ConfigManager::new();
        let handle = config.register("editor", "terminal", schema()).unwrap();
        (config, handle)
    }

    fn read(handle: &OwnerHandle) -> TerminalSettings {
        TerminalSettings::from_values(|key| handle.get(key).ok())
    }

    #[test]
    fn the_schemas_defaults_are_the_defaults() {
        let (_config, handle) = registered();
        assert_eq!(read(&handle), TerminalSettings::default());
        assert_eq!(read(&handle).row_height(), 20.0);
    }

    #[test]
    fn every_setting_reaches_what_the_terminal_reads() {
        let (_config, handle) = registered();
        handle.set(FONT, "Fira Code".to_string()).unwrap();
        handle.set(FONT_SIZE, 26.0).unwrap();
        handle.set(OUTPUT_LINES, 5_000_i64).unwrap();
        handle.set(KEPT_COMMANDS, 12_i64).unwrap();
        handle.set(SCROLLBACK, 0_i64).unwrap();
        let settings = read(&handle);
        assert_eq!(
            settings,
            TerminalSettings {
                font_family: "Fira Code".into(),
                font_size: 26.0,
                output_lines: 5_000,
                kept_commands: 12,
                scrollback_lines: 0,
            }
        );
        assert_eq!(settings.row_height(), 40.0);
    }
}

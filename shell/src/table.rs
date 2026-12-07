//! Structured results as the text a shell command would print.
//!
//! A JSON value becomes aligned text: a list of records is a table (a header
//! row, one record per line, the union of the keys as columns in the order they
//! first appear), one record is `key  value` rows, nested records are
//! indented blocks and nested lists of records are tables under a heading.
//! Numbers are right-aligned, cells wider than the limit end in `…` (unless
//! asked not to), widths count what a monospace font draws (wide characters
//! take two columns, combining marks none).
//!
//! The layout is the same coloured or not: colour is only a [`Role`] on each
//! piece of text, applied by [`to_text`] when the reader has a theme. Without
//! one the text has no escape codes and every record is one line, so `grep` and
//! `awk` work on it.

use serde_json::{Map, Value};

/// What a piece of text is, so a theme can colour it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    /// A column heading or a section title.
    Header,
    /// A field name.
    Key,
    Number,
    Bool,
    /// A missing value (`-`).
    Null,
    /// A status that is fine (`ok`, `running`).
    Ok,
    /// A status that is wrong (`error`, `failed`).
    Err,
    /// A status that deserves a look (`warning`, `paused`).
    Warn,
    /// A command or subcommand name in help text.
    Command,
    /// An option or flag (`--json`).
    Option,
    /// An argument placeholder (`<name>`, `[--opt <int>]` brackets and types).
    Placeholder,
    /// Secondary text: notes, exit statuses.
    Muted,
    /// The word an error is about.
    Emphasis,
}

/// The widest a cell may be before it is cut with an ellipsis.
pub const DEFAULT_WIDTH: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    /// Cells wider than this end in `…`; `None` keeps them whole.
    pub max_width: Option<usize>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            max_width: Some(DEFAULT_WIDTH),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seg {
    pub text: String,
    pub role: Option<Role>,
}

pub type Line = Vec<Seg>;

pub(crate) fn seg(text: impl Into<String>, role: Option<Role>) -> Seg {
    Seg {
        text: text.into(),
        role,
    }
}

/// Columns a character takes in a monospace font.
fn char_width(c: char) -> usize {
    match c as u32 {
        0x0300..=0x036F | 0x200B..=0x200F | 0xFE00..=0xFE0F | 0x20D0..=0x20FF => 0,
        0x1100..=0x115F
        | 0x2E80..=0xA4CF
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE6F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x1F300..=0x1F64F
        | 0x1F900..=0x1F9FF
        | 0x20000..=0x3FFFD => 2,
        _ => 1,
    }
}

pub fn width(text: &str) -> usize {
    text.chars().map(char_width).sum()
}

/// `text` cut to `limit` columns, ending in `…` when it was cut.
fn truncate(text: &str, limit: usize) -> String {
    if width(text) <= limit {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in text.chars() {
        let w = char_width(c);
        if used + w + 1 > limit {
            break;
        }
        out.push(c);
        used += w;
    }
    out.push('…');
    out
}

pub(crate) fn spaces(n: usize) -> Seg {
    seg(" ".repeat(n), None)
}

struct Cell {
    text: String,
    role: Option<Role>,
    number: bool,
}

fn number_text(n: &serde_json::Number) -> String {
    match n.as_f64() {
        Some(f) if n.is_f64() && f.abs() < 1e15 => {
            let text = format!("{f:.3}");
            let text = text.trim_end_matches('0').trim_end_matches('.');
            if text.is_empty() || text == "-" {
                "0".into()
            } else {
                text.to_owned()
            }
        }
        _ => n.to_string(),
    }
}

/// Words that say how something is going, for a colour.
fn status_role(text: &str) -> Option<Role> {
    let lower = text.to_ascii_lowercase();
    let word = lower.split([':', ' ']).next().unwrap_or("");
    match word {
        "ok" | "success" | "succeeded" | "running" | "ready" | "done" | "loaded" | "enabled" => {
            Some(Role::Ok)
        }
        "err" | "error" | "failed" | "fail" | "lost" | "crashed" | "stalled" | "denied" => {
            Some(Role::Err)
        }
        "warn" | "warning" | "paused" | "stopped" | "queued" | "starting" | "idle" => {
            Some(Role::Warn)
        }
        _ => None,
    }
}

fn one_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn is_scalar(value: &Value) -> bool {
    !matches!(value, Value::Array(_) | Value::Object(_))
}

/// A value on one line: a scalar as is, a container summarised.
fn cell(value: &Value) -> Cell {
    let plain = |text: String, role| Cell {
        text,
        role,
        number: false,
    };
    match value {
        Value::Null => plain("-".into(), Some(Role::Null)),
        Value::Bool(b) => plain(b.to_string(), Some(Role::Bool)),
        Value::Number(n) => Cell {
            text: number_text(n),
            role: Some(Role::Number),
            number: true,
        },
        Value::String(s) => plain(one_line(s), status_role(s)),
        Value::Array(items) if items.is_empty() => plain("-".into(), Some(Role::Null)),
        Value::Object(map) if map.is_empty() => plain("-".into(), Some(Role::Null)),
        Value::Array(items) if items.iter().all(is_scalar) => plain(
            items
                .iter()
                .map(|item| cell(item).text)
                .collect::<Vec<_>>()
                .join(", "),
            None,
        ),
        Value::Array(items) => plain(format!("[{} items]", items.len()), None),
        Value::Object(map) => plain(
            map.iter()
                .map(|(key, item)| {
                    let inner = match item {
                        Value::Object(_) | Value::Array(_) if !is_scalar_list(item) => {
                            "…".to_owned()
                        }
                        _ => cell(item).text,
                    };
                    format!("{key}={inner}")
                })
                .collect::<Vec<_>>()
                .join(" "),
            None,
        ),
    }
}

fn is_scalar_list(value: &Value) -> bool {
    matches!(value, Value::Array(items) if items.iter().all(is_scalar))
}

fn limit(options: &Options, text: String) -> String {
    match options.max_width {
        Some(max) => truncate(&text, max),
        None => text,
    }
}

/// A list of records as a table.
fn table(records: &[&Map<String, Value>], indent: usize, options: &Options, out: &mut Vec<Line>) {
    let mut columns: Vec<&str> = Vec::new();
    for record in records {
        for key in record.keys() {
            if !columns.contains(&key.as_str()) {
                columns.push(key);
            }
        }
    }
    let rows: Vec<Vec<Cell>> = records
        .iter()
        .map(|record| {
            columns
                .iter()
                .map(|key| {
                    let mut c = record.get(*key).map_or_else(
                        || Cell {
                            text: "-".into(),
                            role: Some(Role::Null),
                            number: false,
                        },
                        cell,
                    );
                    c.text = limit(options, c.text);
                    c
                })
                .collect()
        })
        .collect();
    // A column of numbers is right-aligned, heading included.
    let numeric: Vec<bool> = (0..columns.len())
        .map(|i| {
            rows.iter()
                .all(|row| row[i].number || row[i].role == Some(Role::Null))
                && rows.iter().any(|row| row[i].number)
        })
        .collect();
    let headers: Vec<String> = columns
        .iter()
        .map(|name| limit(options, (*name).to_owned()))
        .collect();
    let widths: Vec<usize> = (0..columns.len())
        .map(|i| {
            rows.iter()
                .map(|row| width(&row[i].text))
                .chain([width(&headers[i])])
                .max()
                .unwrap_or(0)
        })
        .collect();

    let line = |cells: Vec<(&str, Option<Role>)>| -> Line {
        let mut line: Line = vec![spaces(indent)];
        for (i, (text, role)) in cells.into_iter().enumerate() {
            if i > 0 {
                line.push(spaces(2));
            }
            let pad = widths[i] - width(text);
            if numeric[i] {
                line.push(spaces(pad));
                line.push(seg(text, role));
            } else {
                line.push(seg(text, role));
                line.push(spaces(pad));
            }
        }
        trim_end(line)
    };
    out.push(line(
        headers
            .iter()
            .map(|h| (h.as_str(), Some(Role::Header)))
            .collect(),
    ));
    for row in &rows {
        out.push(line(
            row.iter().map(|c| (c.text.as_str(), c.role)).collect(),
        ));
    }
}

/// A line without the padding after its last text.
pub(crate) fn trim_end(mut line: Line) -> Line {
    while line
        .last()
        .is_some_and(|s| s.role.is_none() && s.text.chars().all(|c| c == ' '))
    {
        line.pop();
    }
    line
}

/// How deep records nest before they are summarised on one line.
const DEPTH: usize = 4;

/// One record as aligned `key  value` rows, then its nested records and lists
/// of records as blocks.
fn record(
    map: &Map<String, Value>,
    indent: usize,
    depth: usize,
    options: &Options,
    out: &mut Vec<Line>,
) {
    let inline = |value: &Value| depth >= DEPTH || is_scalar(value) || is_scalar_list(value);
    let is_table = |value: &Value| {
        matches!(value, Value::Array(items)
            if !items.is_empty() && items.iter().all(Value::is_object))
    };
    let rows: Vec<(&String, Cell)> = map
        .iter()
        .filter(|(_, v)| {
            inline(v) || (!is_table(v) && !matches!(v, Value::Object(m) if !m.is_empty()))
        })
        .map(|(k, v)| {
            let mut c = cell(v);
            c.text = limit(options, c.text);
            (k, c)
        })
        .collect();
    let key_width = rows.iter().map(|(k, _)| width(k)).max().unwrap_or(0);
    let number_width = rows
        .iter()
        .filter(|(_, c)| c.number)
        .map(|(_, c)| width(&c.text))
        .max()
        .unwrap_or(0);
    for (key, c) in &rows {
        let mut line: Line = vec![spaces(indent), seg(key.as_str(), Some(Role::Key))];
        line.push(spaces(key_width - width(key) + 2));
        if c.number {
            line.push(spaces(number_width - width(&c.text)));
        }
        line.push(seg(c.text.clone(), c.role));
        out.push(trim_end(line));
    }
    for (key, value) in map {
        if inline(value) {
            continue;
        }
        match value {
            Value::Array(items) if is_table(value) => {
                out.push(Vec::new());
                out.push(vec![
                    spaces(indent),
                    seg(format!("{key} ({})", items.len()), Some(Role::Header)),
                ]);
                let records: Vec<&Map<String, Value>> =
                    items.iter().filter_map(Value::as_object).collect();
                table(&records, indent, options, out);
            }
            Value::Object(inner) if !inner.is_empty() => {
                out.push(Vec::new());
                out.push(vec![spaces(indent), seg(key.as_str(), Some(Role::Header))]);
                record(inner, indent + 2, depth + 1, options, out);
            }
            _ => {}
        }
    }
}

/// `value` as lines of text.
pub fn layout(value: &Value, options: &Options) -> Vec<Line> {
    let mut out = Vec::new();
    match value {
        Value::Object(map) if map.is_empty() => out.push(vec![seg("(empty)", Some(Role::Null))]),
        Value::Object(map) => record(map, 0, 0, options, &mut out),
        Value::Array(items) if items.is_empty() => {
            out.push(vec![seg("(none)", Some(Role::Null))]);
        }
        Value::Array(items) if items.iter().all(Value::is_object) => {
            let records: Vec<&Map<String, Value>> =
                items.iter().filter_map(Value::as_object).collect();
            table(&records, 0, options, &mut out);
        }
        Value::Array(items) => {
            for item in items {
                let c = cell(item);
                out.push(vec![seg(limit(options, c.text), c.role)]);
            }
        }
        scalar => {
            let c = cell(scalar);
            // A lone string is what it says, whole.
            let text = match scalar {
                Value::String(s) => s.clone(),
                _ => c.text,
            };
            out.push(vec![seg(text, c.role)]);
        }
    }
    out
}

/// Lines as text. `paint` gives the colour of a role; with none the text has no
/// escape codes.
pub fn to_text(lines: &[Line], paint: Option<&dyn Fn(Role) -> Option<(u8, u8, u8)>>) -> String {
    let mut out = String::new();
    for line in lines {
        for part in line {
            let colour = part
                .role
                .zip(paint)
                .and_then(|(role, paint)| paint(role).map(|rgb| (role, rgb)));
            match colour {
                Some((role, (r, g, b))) if !part.text.is_empty() => {
                    let bold = if matches!(role, Role::Header | Role::Emphasis) {
                        "\x1b[1m"
                    } else {
                        ""
                    };
                    out.push_str(&format!("{bold}\x1b[38;2;{r};{g};{b}m{}\x1b[0m", part.text));
                }
                _ => out.push_str(&part.text),
            }
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn text(value: Value) -> String {
        to_text(&layout(&value, &Options::default()), None)
    }

    #[test]
    fn records_are_a_table_with_the_union_of_keys() {
        let out = text(json!([
            {"name": "a", "fps": 59.5, "ok": true},
            {"name": "bbb", "fps": 120, "extra": null},
        ]));
        assert_eq!(
            out,
            "name   fps  ok    extra\n\
             a     59.5  true  -\n\
             bbb    120  -     -\n"
        );
    }

    #[test]
    fn one_record_is_aligned_key_value_rows() {
        let out =
            text(json!({"fps": 60, "frame_ms": 16.667, "state": "Running", "tags": ["a", "b"]}));
        assert_eq!(
            out,
            "fps           60\n\
             frame_ms  16.667\n\
             state     Running\n\
             tags      a, b\n"
        );
    }

    #[test]
    fn numbers_are_right_aligned_and_floats_are_short() {
        let out = text(json!({"a": 5, "bb": 1234.5, "c": 2.0}));
        assert_eq!(
            out,
            "a        5
bb  1234.5
c        2
"
        );
    }

    #[test]
    fn nested_values_are_blocks_and_tables_under_headings() {
        let out = text(json!({
            "window_ms": 500,
            "runtimes": [{"id": 1, "label": "View"}, {"id": 2, "label": "Game"}],
            "limits": {"draw": 10, "deep": {"x": 1}},
            "empty": [],
        }));
        assert_eq!(
            out,
            "window_ms  500\n\
             empty      -\n\
             \n\
             runtimes (2)\n\
             id  label\n\
             \x201  View\n\
             \x202  Game\n\
             \n\
             limits\n\
             \x20\x20draw  10\n\
             \n\
             \x20\x20deep\n\
             \x20\x20\x20\x20x  1\n"
        );
    }

    #[test]
    fn empty_and_scalar_results() {
        assert_eq!(text(json!([])), "(none)\n");
        assert_eq!(text(json!({})), "(empty)\n");
        assert_eq!(text(json!(7)), "7\n");
        assert_eq!(text(json!("a  b")), "a  b\n");
        assert_eq!(text(json!([1, "x"])), "1\nx\n");
    }

    #[test]
    fn long_cells_are_cut_with_an_ellipsis_unless_wide() {
        let long = "x".repeat(60);
        let value = json!([{"v": long}]);
        let cut = to_text(&layout(&value, &Options::default()), None);
        let row = cut.lines().nth(1).unwrap();
        assert_eq!(width(row), 40);
        assert!(row.ends_with('…'));
        let wide = to_text(&layout(&value, &Options { max_width: None }), None);
        assert_eq!(wide.lines().nth(1).unwrap(), "x".repeat(60));
        let tight = to_text(&layout(&value, &Options { max_width: Some(8) }), None);
        assert_eq!(tight.lines().nth(1).unwrap(), "xxxxxxx…");
    }

    #[test]
    fn widths_follow_what_a_font_draws() {
        assert_eq!(width("abc"), 3);
        assert_eq!(width("日本"), 4);
        assert_eq!(width("e\u{301}"), 1);
        assert_eq!(truncate("日本語です", 5), "日本…");
        let out = text(json!([{"n": "日本", "k": 1}, {"n": "ab", "k": 22}]));
        let lines: Vec<&str> = out.lines().collect();
        // Both rows reach the same column for the second field.
        let end = |l: &str| width(l);
        assert_eq!(end(lines[1]), end(lines[2]));
    }

    #[test]
    fn one_record_per_line_and_no_escapes_without_a_theme() {
        let out = text(json!([{"a": "x y", "b": "line1\nline2"}, {"a": "z", "b": "ok"}]));
        assert_eq!(out.lines().count(), 3);
        assert!(!out.contains('\x1b'));
        assert!(out.lines().all(|l| l == l.trim_end()));
    }

    #[test]
    fn roles_are_coloured_by_the_theme_only() {
        let lines = layout(
            &json!([{"state": "Running", "n": 3, "on": true, "x": null}]),
            &Options::default(),
        );
        let paint = |role: Role| match role {
            Role::Ok => Some((0, 255, 0)),
            Role::Number => Some((1, 2, 3)),
            Role::Header => Some((9, 9, 9)),
            _ => None,
        };
        let out = to_text(&lines, Some(&paint));
        assert!(out.contains("\x1b[38;2;0;255;0mRunning\x1b[0m"), "{out:?}");
        assert!(out.contains("\x1b[38;2;1;2;3m3\x1b[0m"), "{out:?}");
        assert!(
            out.contains("\x1b[1m\x1b[38;2;9;9;9mstate\x1b[0m"),
            "{out:?}"
        );
        // A role the theme has no colour for stays as it is.
        assert!(out.contains("true"), "{out:?}");
        assert!(!out.contains("\x1b[38;2;0;0;0m"));
    }

    #[test]
    fn status_words_get_status_roles() {
        assert_eq!(status_role("Running"), Some(Role::Ok));
        assert_eq!(status_role("Failed: device lost"), Some(Role::Err));
        assert_eq!(status_role("Paused"), Some(Role::Warn));
        assert_eq!(status_role("hello"), None);
    }
}

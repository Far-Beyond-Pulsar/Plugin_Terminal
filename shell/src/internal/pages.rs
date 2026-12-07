//! The pages `pulsar` prints about itself: the command list, one command's
//! help, usage and error lines. Each is built as [`Line`]s of [`Role`]d text, so
//! a reader gets the theme's colours and a pipe, a file, the grid or a shell
//! with no highlighter gets the same aligned text without escape codes.

use serde_json::Value;

use super::{first_line, groups, kind, properties, split, words_of, Outcome, Tool, UNKNOWN, USAGE};
use crate::format::Render;
use crate::help::{closest, inline, row, wrap};
use crate::table::{seg, spaces, to_text, width, Line, Role, Seg};

/// What a command printed, before it is turned into text.
pub(super) enum Body {
    None,
    /// Text as it is (a command's own output, already laid out).
    Text(String),
    /// Lines the theme can colour.
    Doc(Vec<Line>),
}

pub(super) struct Out {
    pub stdout: Body,
    pub stderr: Body,
    pub status: i32,
}

impl Out {
    pub fn text(text: String) -> Self {
        Self {
            stdout: Body::Text(text),
            stderr: Body::None,
            status: 0,
        }
    }

    pub fn doc(lines: Vec<Line>) -> Self {
        Self {
            stdout: Body::Doc(lines),
            stderr: Body::None,
            status: 0,
        }
    }

    pub fn fail_text(status: i32, text: String) -> Self {
        Self {
            stdout: Body::None,
            stderr: Body::Text(text),
            status,
        }
    }

    pub fn fail_doc(status: i32, lines: Vec<Line>) -> Self {
        Self {
            stdout: Body::None,
            stderr: Body::Doc(lines),
            status,
        }
    }

    /// Text for each stream: coloured for a reader of it, plain otherwise.
    pub fn finish(self, render: &Render) -> Outcome {
        let paint = |reader: bool, body: Body| -> String {
            match body {
                Body::None => String::new(),
                Body::Text(text) => text,
                Body::Doc(lines) => match render.highlighter {
                    Some(highlighter) if reader => {
                        let paint = |role| highlighter.role_color(role);
                        to_text(&lines, Some(&paint))
                    }
                    _ => to_text(&lines, None),
                },
            }
        };
        Outcome {
            stdout: paint(render.color, self.stdout),
            stderr: paint(render.color_err, self.stderr),
            status: self.status,
        }
    }
}

fn t(text: impl Into<String>, role: Role) -> Seg {
    seg(text, Some(role))
}

fn heading(text: &str) -> Line {
    vec![t(text, Role::Header)]
}

fn blank() -> Line {
    Vec::new()
}

/// `pulsar show performance [--window-ms <int>]`, styled.
pub(super) fn usage_line(tool: &Tool) -> Line {
    let (command, sub) = split(&tool.name);
    let mut line = vec![
        t("pulsar", Role::Command),
        spaces(1),
        t(command, Role::Command),
    ];
    if !sub.is_empty() {
        line.push(spaces(1));
        line.push(t(words_of(sub), Role::Command));
    }
    for (name, schema, required) in properties(tool) {
        line.push(spaces(1));
        if required {
            line.push(t(format!("<{}>", words_of(&name)), Role::Placeholder));
        } else {
            line.push(t("[", Role::Placeholder));
            line.push(t(format!("--{}", words_of(&name)), Role::Option));
            line.push(t(format!(" <{}>]", kind(schema)), Role::Placeholder));
        }
    }
    line
}

fn title_of(tool: &Tool) -> &str {
    if tool.title.is_empty() {
        first_line(&tool.description)
    } else {
        &tool.title
    }
}

/// Options every command takes.
fn output_options(columns: usize) -> Vec<Line> {
    let name = |text: &str| vec![t(text, Role::Option)];
    let with_arg =
        |flag: &str, arg: &str| vec![t(flag, Role::Option), spaces(1), t(arg, Role::Placeholder)];
    let rows: [(Vec<Seg>, &str); 3] = [
        (name("--json"), "The result as JSON, highlighted."),
        (
            with_arg("--format", "<name>"),
            "table (the default for structured results), json or plain; plain is the text as the command printed it.",
        ),
        (
            vec![t("--wide", Role::Option), spaces(2), t("--no-trunc", Role::Option)],
            "Keep table cells whole.",
        ),
    ];
    let left_width = rows
        .iter()
        .map(|(left, _)| left.iter().map(|s| width(&s.text)).sum::<usize>())
        .max()
        .unwrap_or(0);
    let mut lines = vec![heading("Output options (every command)")];
    for (left, desc) in rows {
        lines.extend(row(2, left, left_width, desc, None, columns));
    }
    lines
}

fn example(parts: &[(&str, Role)]) -> Line {
    let mut line = vec![spaces(2)];
    for (index, (text, role)) in parts.iter().enumerate() {
        if index > 0 {
            line.push(spaces(1));
        }
        line.push(t(*text, *role));
    }
    line
}

/// `pulsar`, `pulsar help`: every command with its subcommands.
pub(super) fn help_page(tools: &[Tool], columns: usize) -> Vec<Line> {
    let mut lines = vec![
        heading("Usage"),
        vec![
            spaces(2),
            t("pulsar", Role::Command),
            spaces(1),
            t("<command> [subcommand] [arguments]", Role::Placeholder),
        ],
        vec![
            spaces(2),
            t("pulsar help", Role::Command),
            spaces(1),
            t("[<command> [subcommand]]", Role::Placeholder),
        ],
        blank(),
    ];
    lines.extend(output_options(columns));
    lines.push(blank());
    lines.push(heading("Commands"));
    if tools.is_empty() {
        lines.push(vec![
            spaces(2),
            t("No commands are available.", Role::Muted),
        ]);
    }
    let all = groups(tools);
    let name_width = all
        .iter()
        .flat_map(|(_, members)| members.iter())
        .map(|tool| width(&words_of(split(&tool.name).1)))
        .max()
        .unwrap_or(0);
    for (command, members) in &all {
        lines.push(vec![spaces(2), t(command.as_str(), Role::Command)]);
        for tool in members {
            let sub = words_of(split(&tool.name).1);
            lines.extend(row(
                4,
                vec![t(sub, Role::Command)],
                name_width,
                title_of(tool),
                None,
                columns,
            ));
        }
    }
    if let Some((command, members)) = all.first() {
        let sub = members
            .first()
            .map_or(String::new(), |tool| words_of(split(&tool.name).1));
        lines.push(blank());
        lines.push(heading("Examples"));
        lines.push(example(&[
            ("pulsar", Role::Command),
            (command, Role::Command),
            (&sub, Role::Command),
        ]));
        lines.push(example(&[
            ("pulsar", Role::Command),
            (command, Role::Command),
            (&sub, Role::Command),
            ("--json", Role::Option),
        ]));
        lines.push(example(&[
            ("pulsar", Role::Command),
            ("help", Role::Command),
            (command, Role::Command),
        ]));
    }
    lines.push(blank());
    lines.push(heading("Exit status"));
    for (code, what) in [
        ("0", "done"),
        ("1", "the command failed"),
        ("2", "bad arguments or an unknown subcommand"),
        ("127", "no such command"),
    ] {
        lines.extend(row(
            2,
            vec![t(code, Role::Number)],
            3,
            what,
            Some(Role::Muted),
            columns,
        ));
    }
    lines
}

/// `pulsar help show performance`, `pulsar show performance --help`.
pub(super) fn tool_page(tool: &Tool, columns: usize) -> Vec<Line> {
    let mut lines = vec![heading("Usage"), {
        let mut line = vec![spaces(2)];
        line.extend(usage_line(tool));
        line
    }];
    let description = tool.description.trim();
    if !description.is_empty() {
        lines.push(blank());
        for text in wrap(description, columns.saturating_sub(2)) {
            lines.push(if text.is_empty() {
                blank()
            } else {
                vec![spaces(2), seg(text, None)]
            });
        }
    }
    let props = properties(tool);
    if !props.is_empty() {
        lines.push(blank());
        lines.push(heading("Arguments"));
        let left_of = |name: &str, schema: &Value, required: bool| {
            let mut left = vec![t(format!("--{}", words_of(name)), Role::Option), spaces(1)];
            left.push(t(format!("<{}>", kind(schema)), Role::Placeholder));
            if required {
                left.push(t(" (required)", Role::Muted));
            }
            left
        };
        let left_width = props
            .iter()
            .map(|(name, schema, required)| {
                left_of(name, schema, *required)
                    .iter()
                    .map(|s| width(&s.text))
                    .sum::<usize>()
            })
            .max()
            .unwrap_or(0);
        for (name, schema, required) in &props {
            let note = schema
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("");
            lines.extend(row(
                2,
                left_of(name, schema, *required),
                left_width,
                note,
                None,
                columns,
            ));
        }
    }
    lines.push(blank());
    lines.extend(output_options(columns));
    let (command, sub) = split(&tool.name);
    let sub = words_of(sub);
    let base: Vec<(&str, Role)> = [
        ("pulsar", Role::Command),
        (command, Role::Command),
        (sub.as_str(), Role::Command),
    ]
    .into_iter()
    .filter(|(text, _)| !text.is_empty())
    .collect();
    lines.push(blank());
    lines.push(heading("Examples"));
    lines.push(example(&base));
    let mut json = base;
    json.push(("--json", Role::Option));
    lines.push(example(&json));
    lines
}

/// `pulsar help show`: one command's subcommands.
pub(super) fn group_page(command: &str, members: &[&Tool], columns: usize) -> Vec<Line> {
    let mut lines = vec![
        heading("Usage"),
        vec![
            spaces(2),
            t("pulsar", Role::Command),
            spaces(1),
            t(command, Role::Command),
            spaces(1),
            t("<subcommand> [arguments]", Role::Placeholder),
        ],
        blank(),
        heading("Subcommands"),
    ];
    let name_width = members
        .iter()
        .map(|tool| width(&words_of(split(&tool.name).1)))
        .max()
        .unwrap_or(0);
    for tool in members {
        lines.extend(row(
            2,
            vec![t(words_of(split(&tool.name).1), Role::Command)],
            name_width,
            title_of(tool),
            None,
            columns,
        ));
    }
    lines
}

fn error_line(parts: Vec<Seg>) -> Line {
    parts
}

/// `pulsar: <message>` with the `backticked` words emphasised.
pub(super) fn message(message: &str) -> Line {
    let mut line = vec![t("pulsar: ", Role::Err)];
    line.extend(inline(message, Some(Role::Err), Role::Emphasis));
    line
}

/// `pulsar: <message>` and the usage line under it.
pub(super) fn bad_arguments(tool: &Tool, text: &str) -> Out {
    let mut usage = vec![t("usage: ", Role::Muted)];
    usage.extend(usage_line(tool));
    Out::fail_doc(USAGE, vec![message(text), usage])
}

fn quoted(text: &str, role: Role) -> Seg {
    t(format!("`{text}`"), role)
}

pub(super) fn unknown(word: &str, tools: &[Tool]) -> Out {
    let names: Vec<String> = groups(tools)
        .into_iter()
        .map(|(command, _)| command)
        .collect();
    let near = closest(word, &names);
    let mut line = vec![
        t("pulsar: unknown command ", Role::Err),
        quoted(word, Role::Emphasis),
    ];
    if !near.is_empty() {
        line.push(t(", did you mean ", Role::Err));
        for (index, name) in near.iter().enumerate() {
            if index > 0 {
                line.push(t(" or ", Role::Err));
            }
            line.push(quoted(name, Role::Command));
        }
        line.push(t("?", Role::Err));
    }
    line.push(t(" (", Role::Muted));
    line.push(quoted("pulsar help", Role::Command));
    line.push(t(" lists the commands)", Role::Muted));
    Out::fail_doc(UNKNOWN, vec![error_line(line)])
}

pub(super) fn no_subcommand(command: &str, word: &str, members: &[&Tool]) -> Out {
    let subs: Vec<String> = members
        .iter()
        .map(|tool| words_of(split(&tool.name).1))
        .filter(|sub| !sub.is_empty())
        .collect();
    let near = closest(word, &subs);
    let mut line = vec![
        t(format!("pulsar {command}: no subcommand "), Role::Err),
        quoted(word, Role::Emphasis),
    ];
    if !near.is_empty() {
        line.push(t(", did you mean ", Role::Err));
        for (index, name) in near.iter().enumerate() {
            if index > 0 {
                line.push(t(" or ", Role::Err));
            }
            line.push(quoted(name, Role::Command));
        }
        line.push(t("?", Role::Err));
    }
    line.push(t("; available: ", Role::Err));
    for (index, sub) in subs.iter().enumerate() {
        if index > 0 {
            line.push(t(", ", Role::Err));
        }
        line.push(t(sub.as_str(), Role::Command));
    }
    Out::fail_doc(USAGE, vec![error_line(line)])
}

/// `pulsar show` alone: what to type next (an error: status 2).
pub(super) fn missing_subcommand(command: &str, members: &[&Tool], columns: usize) -> Out {
    let mut lines = vec![message(&format!("`{command}` needs a subcommand")), blank()];
    lines.extend(group_page(command, members, columns));
    Out::fail_doc(USAGE, lines)
}

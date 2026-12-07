//! `pulsar <command> [subcommand] [arguments]`: the engine's own commands.
//!
//! A command line whose first word is exactly `pulsar` never reaches the
//! system: the shell hands the rest of the words to the engine's command
//! catalogue (the host, [`Host`]) and prints what comes back. The shell knows
//! no command; the host lists its commands ([`Tool`]: a name, a description
//! and a JSON Schema of its arguments) and runs one.
//!
//! **Words to a command.** A command is named by words joined with `_`
//! (hyphens count as `_`, case is ignored): `pulsar show performance` runs
//! `show_performance`, `pulsar profile frame-times` runs `profile_frame_times`.
//! The first word is the command and the rest of the name its subcommand. The
//! longest run of leading words that names a command wins; the words after it
//! are its arguments.
//!
//! **Arguments** follow the command's schema: `--name value`, `--name=value`,
//! `name=value`, `--flag` / `--no-flag` for a true or false, and bare words
//! for the required arguments in the order the schema lists them. A value is
//! read as the schema's type (text, whole number, number, true/false, or JSON
//! for a list or an object). Quoting and escaping are the shell's: this
//! receives the words after the parser and expansion.
//!
//! **Status.** 0 done, 1 the command reported a failure, 2 bad arguments or a
//! command that has no such subcommand, 127 no such command.

use std::fmt;
use std::sync::Arc;

use serde_json::{Map, Value};

use crate::format::{present, Format, Render, Want};
use crate::parse::{Command, Part};

/// One command the host offers.
#[derive(Debug, Clone, PartialEq)]
pub struct Tool {
    /// The name, lowercase words joined by `_` (`show_performance`).
    pub name: String,
    /// A short title.
    pub title: String,
    /// What it does.
    pub description: String,
    /// The JSON Schema of its arguments: an object with `properties` and
    /// `required`.
    pub schema: Value,
}

/// What a command printed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub text: String,
    /// The same result as JSON, when the command has one (`--json` prints it).
    pub structured: Option<String>,
    /// The command failed; `text` says why.
    pub is_error: bool,
}

/// Where the commands come from.
pub trait Host: Send + Sync {
    /// Every command now.
    fn tools(&self) -> Vec<Tool>;
    /// Run `name` with `arguments` (a JSON object as text); `None` when the
    /// host has no such command. Called off the UI thread.
    fn call(&self, name: &str, arguments: &str) -> Option<Reply>;
}

/// A [`Host`] a [`Shell`](crate::Shell) carries.
#[derive(Clone)]
pub struct HostRef(pub Arc<dyn Host>);

impl fmt::Debug for HostRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("HostRef(..)")
    }
}

/// Whether the command's first word is exactly `pulsar`, typed as text (quoted
/// or not, not a variable or a path such as `./pulsar`).
pub fn is_internal(command: &Command) -> bool {
    let Some(word) = command.words.first() else {
        return false;
    };
    // `pul"sar"` is the word `pulsar` too; a variable is not text.
    let mut text = String::new();
    for part in &word.0 {
        match part {
            Part::Text { text: piece, .. } => text.push_str(piece),
            Part::Var { .. } => return false,
        }
    }
    text == COMMAND
}

/// The word that makes a command line an engine command.
pub const COMMAND: &str = "pulsar";

/// What running the words produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub stdout: String,
    pub stderr: String,
    pub status: i32,
}

impl Outcome {
    fn out(text: String) -> Self {
        Self {
            stdout: text,
            stderr: String::new(),
            status: 0,
        }
    }

    fn fail(status: i32, text: String) -> Self {
        Self {
            stdout: String::new(),
            stderr: text,
            status,
        }
    }
}

pub const UNKNOWN: i32 = 127;
pub const USAGE: i32 = 2;

/// Words as a name: lowercase, hyphens as underscores.
pub(crate) fn normal(word: &str) -> String {
    word.to_ascii_lowercase().replace('-', "_")
}

fn words_of(name: &str) -> String {
    name.replace('_', "-")
}

/// The command and subcommand of a tool name (`show_performance`).
fn split(name: &str) -> (&str, &str) {
    name.split_once('_').unwrap_or((name, ""))
}

/// Tools by command, each with its subcommands, in name order.
fn groups(tools: &[Tool]) -> Vec<(String, Vec<&Tool>)> {
    let mut sorted: Vec<&Tool> = tools.iter().collect();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));
    let mut groups: Vec<(String, Vec<&Tool>)> = Vec::new();
    for tool in sorted {
        let command = split(&tool.name).0.to_owned();
        match groups.last_mut() {
            Some((name, members)) if *name == command => members.push(tool),
            _ => groups.push((command, vec![tool])),
        }
    }
    groups
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or("").trim()
}

/// The list of commands and subcommands.
pub fn help_text(tools: &[Tool]) -> String {
    let mut text = String::from(
        "pulsar <command> [subcommand] [arguments]   run an engine command\n\
         pulsar help <command> [subcommand]          list a command's subcommands or arguments\n\
         <command> --json | --format json|plain      show the result as JSON, or as plain text\n\n",
    );
    if tools.is_empty() {
        text.push_str("No commands are available.\n");
        return text;
    }
    for (command, members) in groups(tools) {
        text.push_str(&format!("{command}\n"));
        for tool in members {
            let sub = words_of(split(&tool.name).1);
            let title = if tool.title.is_empty() {
                first_line(&tool.description)
            } else {
                &tool.title
            };
            text.push_str(&format!("  {sub:<24}{title}\n"));
        }
    }
    text
}

/// A property's type as the usage line words it.
fn kind(schema: &Value) -> &str {
    match schema.get("type").and_then(Value::as_str) {
        Some("integer") => "int",
        Some("number") => "number",
        Some("boolean") => "bool",
        Some("array") => "json-list",
        Some("object") => "json-object",
        _ => "text",
    }
}

fn properties(tool: &Tool) -> Vec<(String, &Value, bool)> {
    let required: Vec<&str> = tool
        .schema
        .get("required")
        .and_then(Value::as_array)
        .map(|names| names.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let Some(all) = tool.schema.get("properties").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut ordered: Vec<(String, &Value, bool)> = required
        .iter()
        .filter_map(|name| {
            all.get(*name)
                .map(|schema| ((*name).to_owned(), schema, true))
        })
        .collect();
    let mut rest: Vec<_> = all
        .iter()
        .filter(|(name, _)| !required.contains(&name.as_str()))
        .collect();
    rest.sort_by(|a, b| a.0.cmp(b.0));
    ordered.extend(
        rest.into_iter()
            .map(|(name, schema)| (name.clone(), schema, false)),
    );
    ordered
}

/// `pulsar show performance [--window-ms <int>]`.
fn usage(tool: &Tool) -> String {
    let (command, sub) = split(&tool.name);
    let mut line = format!("pulsar {command}");
    if !sub.is_empty() {
        line.push(' ');
        line.push_str(&words_of(sub));
    }
    for (name, schema, required) in properties(tool) {
        let name = words_of(&name);
        if required {
            line.push_str(&format!(" <{name}>"));
        } else {
            line.push_str(&format!(" [--{name} <{}>]", kind(schema)));
        }
    }
    line
}

fn tool_help(tool: &Tool) -> String {
    let mut text = format!("{}\n\n{}\n", usage(tool), tool.description.trim());
    let props = properties(tool);
    if !props.is_empty() {
        text.push_str("\nArguments:\n");
        for (name, schema, required) in props {
            let note = schema
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("");
            let required = if required { " (required)" } else { "" };
            text.push_str(&format!(
                "  --{:<22}{}{required}  {note}\n",
                words_of(&name),
                kind(schema)
            ));
        }
    }
    text
}

fn find<'a>(tools: &'a [Tool], name: &str) -> Option<&'a Tool> {
    tools.iter().find(|tool| normal(&tool.name) == name)
}

/// The tools of one command (`show`), if any.
fn group<'a>(tools: &'a [Tool], command: &str) -> Vec<&'a Tool> {
    let mut members: Vec<&Tool> = tools
        .iter()
        .filter(|tool| normal(split(&tool.name).0) == command)
        .collect();
    members.sort_by(|a, b| a.name.cmp(&b.name));
    members
}

fn group_help(command: &str, members: &[&Tool]) -> String {
    let mut text = format!("pulsar {command} <subcommand> [arguments]\n\n");
    for tool in members {
        let sub = words_of(split(&tool.name).1);
        let title = if tool.title.is_empty() {
            first_line(&tool.description)
        } else {
            &tool.title
        };
        text.push_str(&format!("  {sub:<24}{title}\n"));
    }
    text
}

/// The leading words that can name a command (not options or `name=value`).
fn name_words(words: &[String]) -> usize {
    words
        .iter()
        .take_while(|word| !word.starts_with('-') && !word.contains('='))
        .count()
}

/// The longest run of leading words that names a tool: the tool and how many
/// words it took.
fn resolve<'a>(tools: &'a [Tool], words: &[String]) -> Option<(&'a Tool, usize)> {
    (1..=name_words(words)).rev().find_map(|count| {
        let name = normal(&words[..count].join("_"));
        find(tools, &name).map(|tool| (tool, count))
    })
}

fn help_for(tools: &[Tool], words: &[String]) -> Outcome {
    if words.is_empty() {
        return Outcome::out(help_text(tools));
    }
    if let Some((tool, count)) = resolve(tools, words) {
        if count == words.len() {
            return Outcome::out(tool_help(tool));
        }
    }
    let command = normal(&words[0]);
    let members = group(tools, &command);
    if members.is_empty() {
        return unknown(&words[0]);
    }
    if words.len() > 1 {
        return no_subcommand(&command, &words[1], &members);
    }
    Outcome::out(group_help(&command, &members))
}

fn unknown(word: &str) -> Outcome {
    Outcome::fail(
        UNKNOWN,
        format!("pulsar: unknown command `{word}` (`pulsar help` lists the commands)\n"),
    )
}

fn no_subcommand(command: &str, word: &str, members: &[&Tool]) -> Outcome {
    let subs: Vec<String> = members
        .iter()
        .map(|tool| words_of(split(&tool.name).1))
        .filter(|sub| !sub.is_empty())
        .collect();
    Outcome::fail(
        USAGE,
        format!(
            "pulsar {command}: no subcommand `{word}`; available: {}\n",
            subs.join(", ")
        ),
    )
}

fn truthy(text: &str) -> Option<bool> {
    match text.to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Some(true),
        "false" | "no" | "off" | "0" => Some(false),
        _ => None,
    }
}

/// `text` as the property's type.
fn coerce(name: &str, schema: &Value, text: &str) -> Result<Value, String> {
    let bad = |what: &str| format!("`{}` must be {what}, not `{text}`", words_of(name));
    match schema.get("type").and_then(Value::as_str) {
        Some("integer") => text
            .parse::<i64>()
            .map(Value::from)
            .map_err(|_| bad("a whole number")),
        Some("number") => text
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .and_then(|n| serde_json::Number::from_f64(n).map(Value::Number))
            .ok_or_else(|| bad("a number")),
        Some("boolean") => truthy(text)
            .map(Value::Bool)
            .ok_or_else(|| bad("true or false")),
        Some("array") | Some("object") => {
            serde_json::from_str(text).map_err(|_| bad("JSON (quote it)"))
        }
        _ => Ok(Value::String(text.to_owned())),
    }
}

fn is_boolean(schema: &Value) -> bool {
    schema.get("type").and_then(Value::as_str) == Some("boolean")
}

/// The JSON object of arguments for `tool` from the words after its name.
fn arguments(tool: &Tool, words: &[String]) -> Result<String, String> {
    let props = properties(tool);
    let lookup = |name: &str| {
        let name = normal(name);
        props.iter().find(|(known, _, _)| normal(known) == name)
    };
    let mut values = Map::new();
    let mut positional: Vec<&str> = Vec::new();
    let mut only_positional = false;
    let mut words = words.iter();
    while let Some(word) = words.next() {
        let word = word.as_str();
        if only_positional {
            positional.push(word);
            continue;
        }
        if word == "--" {
            only_positional = true;
            continue;
        }
        if let Some(option) = word.strip_prefix("--") {
            let (name, inline) = match option.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (option, None),
            };
            let (name, negated) = match lookup(name) {
                Some(found) => (found, false),
                None => match name.strip_prefix("no-").and_then(|n| lookup(n)) {
                    Some(found) if is_boolean(found.1) && inline.is_none() => (found, true),
                    _ => return Err(unknown_argument(tool, name)),
                },
            };
            let (key, schema, _) = name;
            let value = match (inline, negated) {
                (_, true) => Value::Bool(false),
                (Some(value), _) => coerce(key, schema, value)?,
                (None, _) if is_boolean(schema) => Value::Bool(true),
                (None, _) => {
                    let next = words
                        .next()
                        .ok_or_else(|| format!("`--{}` needs a value", words_of(key)))?;
                    coerce(key, schema, next)?
                }
            };
            values.insert(key.clone(), value);
            continue;
        }
        if let Some((name, value)) = word.split_once('=') {
            if let Some((key, schema, _)) = lookup(name) {
                values.insert(key.clone(), coerce(key, schema, value)?);
                continue;
            }
        }
        positional.push(word);
    }

    // Bare words fill the required arguments, in the schema's order.
    let mut required = props
        .iter()
        .filter(|(key, _, required)| *required && !values.contains_key(key))
        .collect::<Vec<_>>()
        .into_iter();
    for word in positional {
        let Some((key, schema, _)) = required.next() else {
            return Err(format!("unexpected argument `{word}`"));
        };
        values.insert(key.clone(), coerce(key, schema, word)?);
    }
    if let Some((key, _, _)) = props
        .iter()
        .find(|(key, _, required)| *required && !values.contains_key(key))
    {
        return Err(format!("missing required argument `{}`", words_of(key)));
    }
    Ok(Value::Object(values).to_string())
}

fn unknown_argument(tool: &Tool, name: &str) -> String {
    let known: Vec<String> = properties(tool)
        .iter()
        .map(|(key, _, _)| format!("--{}", words_of(key)))
        .collect();
    if known.is_empty() {
        format!("unknown argument `--{name}`; this command takes none")
    } else {
        format!("unknown argument `--{name}`; it takes {}", known.join(", "))
    }
}

/// Run `pulsar <words>` with no colour: `words` are what follows `pulsar`,
/// after the shell's quoting and expansion.
pub fn execute(host: Option<&dyn Host>, words: &[String]) -> Outcome {
    execute_with(host, words, &Render::PLAIN)
}

/// The output flags every command takes: `--json`, `--format <name>`
/// (`--format=<name>`). A command with an argument of that name keeps it.
/// Returns the words without them and what was asked.
fn output_flags(tool: &Tool, words: &[String]) -> Result<(Vec<String>, Want), String> {
    let own = |name: &str| {
        properties(tool)
            .iter()
            .any(|(key, _, _)| normal(key) == name)
    };
    let mut want = Want::Auto;
    let mut rest = Vec::new();
    let mut iter = words.iter();
    while let Some(word) = iter.next() {
        match word.as_str() {
            "--" => {
                rest.push(word.clone());
                rest.extend(iter.by_ref().cloned());
            }
            "--json" if !own("json") => want = Want::Format(Format::Json),
            "--format" if !own("format") => {
                let name = iter.next().ok_or("`--format` needs a value")?;
                want = format_named(name)?;
            }
            other if other.starts_with("--format=") && !own("format") => {
                want = format_named(&other["--format=".len()..])?;
            }
            _ => rest.push(word.clone()),
        }
    }
    Ok((rest, want))
}

fn format_named(name: &str) -> Result<Want, String> {
    Format::from_name(name).map(Want::Format).ok_or_else(|| {
        format!(
            "unknown format `{name}`; choose {}",
            Format::NAMES.join(", ")
        )
    })
}

/// Run `pulsar <words>`, showing structured output as `render` says.
pub fn execute_with(host: Option<&dyn Host>, words: &[String], render: &Render) -> Outcome {
    let Some(host) = host else {
        return Outcome::fail(
            1,
            "pulsar: the engine's commands are not available in this terminal\n".into(),
        );
    };
    let tools = host.tools();
    let Some(first) = words.first().map(String::as_str) else {
        return Outcome::out(help_text(&tools));
    };
    if matches!(first, "help" | "--help" | "-h" | "?") {
        return help_for(&tools, &words[1..]);
    }
    let Some((tool, count)) = resolve(&tools, words) else {
        let command = normal(first);
        let members = group(&tools, &command);
        return match (members.is_empty(), words.get(1)) {
            (true, _) => unknown(first),
            (false, Some(sub)) if !sub.starts_with('-') => no_subcommand(&command, sub, &members),
            (false, _) => Outcome::fail(USAGE, group_help(&command, &members)),
        };
    };
    let rest = &words[count..];
    if rest
        .iter()
        .any(|word| matches!(word.as_str(), "--help" | "-h"))
    {
        return Outcome::out(tool_help(tool));
    }
    let bad = |message: String| {
        Outcome::fail(
            USAGE,
            format!("pulsar: {message}\nusage: {}\n", usage(tool)),
        )
    };
    let (rest, want) = match output_flags(tool, rest) {
        Ok(found) => found,
        Err(message) => return bad(message),
    };
    let json = match arguments(tool, &rest) {
        Ok(json) => json,
        Err(message) => return bad(message),
    };
    match host.call(&tool.name, &json) {
        None => unknown(first),
        Some(reply) if reply.is_error => {
            let mut text = reply.text;
            if !text.ends_with('\n') {
                text.push('\n');
            }
            Outcome::fail(1, text)
        }
        Some(reply) => match present(&reply.text, reply.structured.as_deref(), want, render) {
            Ok(text) => Outcome::out(text),
            Err(message) => Outcome::fail(1, format!("pulsar: {message}\n")),
        },
    }
}

/// What Tab offers after `pulsar` for the words typed so far (`words` are the
/// complete words after `pulsar`, `prefix` the one being typed). Hyphens stand
/// for the underscores of a name.
pub fn complete_words(host: &dyn Host, words: &[String], prefix: &str) -> Vec<String> {
    let tools = host.tools();
    let mut words = words;
    let mut candidates = std::collections::BTreeSet::new();
    let help = words.first().is_some_and(|word| word == "help");
    if help {
        words = &words[1..];
    }
    let prefix_normal = normal(prefix.trim_start_matches(['"', '\'']));
    let wanted = |name: &str| normal(name).starts_with(&prefix_normal);

    match resolve(&tools, words) {
        // A whole command is typed: its arguments.
        Some((tool, count)) if count == words.len() || prefix.starts_with('-') => {
            if count == words.len() && !prefix.starts_with('-') && !help {
                // `pulsar tasks list ` offers the other subcommands that
                // continue the name (`frame` -> `frame-times`) only while
                // the prefix is a word, so offer its options.
                for (name, _, _) in properties(tool) {
                    let option = format!("--{}", words_of(&name));
                    if prefix.is_empty() {
                        candidates.insert(option);
                    }
                }
                if prefix.is_empty() {
                    candidates.insert("--help".to_owned());
                }
            } else if prefix.starts_with('-') && !help {
                for (name, _, _) in properties(tool) {
                    let option = format!("--{}", words_of(&name));
                    if option.starts_with(&prefix.to_ascii_lowercase()) {
                        candidates.insert(option);
                    }
                }
                if "--help".starts_with(prefix) {
                    candidates.insert("--help".to_owned());
                }
            }
        }
        _ => match words {
            [] => {
                for (command, _) in groups(&tools) {
                    if wanted(&command) {
                        candidates.insert(command);
                    }
                }
                if !help && wanted("help") {
                    candidates.insert("help".to_owned());
                }
            }
            [command, ..] => {
                let command = normal(command);
                for tool in group(&tools, &command) {
                    let sub = split(&tool.name).1;
                    // What follows the words already typed after the command.
                    let typed = normal(&words[1..].join("_"));
                    let remainder = if typed.is_empty() {
                        Some(sub.to_owned())
                    } else {
                        normal(sub)
                            .strip_prefix(&format!("{typed}_"))
                            .map(str::to_owned)
                    };
                    if let Some(remainder) = remainder.filter(|r| !r.is_empty()) {
                        if wanted(&remainder) {
                            candidates.insert(words_of(&remainder));
                        }
                    }
                }
            }
        },
    }
    candidates.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Fake {
        calls: Mutex<Vec<(String, String)>>,
    }

    impl Host for Fake {
        fn tools(&self) -> Vec<Tool> {
            let tool = |name: &str, title: &str, schema: Value| Tool {
                name: name.into(),
                title: title.into(),
                description: format!("{title} (long)"),
                schema,
            };
            vec![
                tool(
                    "show_performance",
                    "Show performance",
                    json!({"type":"object","properties":{
                        "window_ms":{"type":"integer","description":"How long"},
                        "verbose":{"type":"boolean"}}}),
                ),
                tool(
                    "profile_frame_times",
                    "Frame times",
                    json!({"type":"object","properties":{"limit":{"type":"integer"}}}),
                ),
                tool(
                    "logs_query",
                    "Query the log",
                    json!({"type":"object","properties":{
                        "text":{"type":"string"},"tail":{"type":"integer"},
                        "ids":{"type":"array"},"ratio":{"type":"number"}},
                        "required":["text"]}),
                ),
                tool(
                    "fail_always",
                    "Fails",
                    json!({"type":"object","properties":{}}),
                ),
            ]
        }

        fn call(&self, name: &str, arguments: &str) -> Option<Reply> {
            self.calls
                .lock()
                .unwrap()
                .push((name.to_owned(), arguments.to_owned()));
            match name {
                "fail_always" => Some(Reply {
                    text: "it failed".into(),
                    is_error: true,
                    structured: None,
                }),
                _ => Some(Reply {
                    text: format!("ran {name} {arguments}"),
                    is_error: false,
                    structured: None,
                }),
            }
        }
    }

    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_owned).collect()
    }

    fn run(host: &Fake, line: &str) -> Outcome {
        execute(Some(host), &words(line))
    }

    #[test]
    fn show_performance_runs_the_command() {
        let host = Fake::default();
        let outcome = run(&host, "show performance");
        assert_eq!(outcome.status, 0);
        assert_eq!(outcome.stdout, "ran show_performance {}\n");
        assert_eq!(host.calls.lock().unwrap()[0].0, "show_performance");
    }

    #[test]
    fn arguments_follow_the_schema() {
        let host = Fake::default();
        let args = |line: &str| {
            host.calls.lock().unwrap().clear();
            let outcome = run(&host, line);
            (outcome.status, host.calls.lock().unwrap().last().cloned())
        };
        let (status, call) = args("show performance --window-ms 100 --verbose");
        assert_eq!(status, 0);
        assert_eq!(
            serde_json::from_str::<Value>(&call.unwrap().1).unwrap(),
            json!({"window_ms":100,"verbose":true})
        );
        let (_, call) = args("show performance window_ms=7 --no-verbose");
        assert_eq!(
            serde_json::from_str::<Value>(&call.unwrap().1).unwrap(),
            json!({"window_ms":7,"verbose":false})
        );
        // A bare word fills the required argument; a hyphen is an underscore.
        let (_, call) = args("logs query hello --tail=5 --ids [1,2] --ratio 0.5");
        assert_eq!(
            serde_json::from_str::<Value>(&call.unwrap().1).unwrap(),
            json!({"text":"hello","tail":5,"ids":[1,2],"ratio":0.5})
        );
        let (_, call) = args("profile frame-times");
        assert_eq!(call.unwrap().0, "profile_frame_times");
        let (_, call) = args("PROFILE Frame_Times --limit 3");
        assert_eq!(call.unwrap().1, r#"{"limit":3}"#);
        // `--` ends the options.
        let (_, call) = args("logs query -- --tail");
        assert_eq!(call.unwrap().1, r#"{"text":"--tail"}"#);
    }

    #[test]
    fn bad_arguments_are_status_2() {
        let host = Fake::default();
        for line in [
            "show performance --window-ms abc",
            "show performance --nope",
            "show performance extra",
            "logs query",
            "show performance --window-ms",
            "logs query a --ids notjson",
            "show nothing",
            "show",
        ] {
            let outcome = run(&host, line);
            assert_eq!(outcome.status, USAGE, "{line}: {outcome:?}");
            assert!(outcome.stdout.is_empty(), "{line}");
            assert!(outcome.stderr.starts_with("pulsar"), "{line}: {outcome:?}");
        }
        assert!(host.calls.lock().unwrap().is_empty(), "nothing ran");
        assert!(run(&host, "show performance --window-ms abc")
            .stderr
            .contains("usage: pulsar show performance"));
    }

    #[test]
    fn unknown_command_is_127() {
        let host = Fake::default();
        let outcome = run(&host, "frobnicate now");
        assert_eq!(outcome.status, UNKNOWN);
        assert!(outcome.stderr.contains("unknown command `frobnicate`"));
        // `help` names resolve the same way.
        assert_eq!(run(&host, "help frobnicate").status, UNKNOWN);
    }

    #[test]
    fn failure_of_a_command_is_status_1_on_stderr() {
        let host = Fake::default();
        let outcome = run(&host, "fail always");
        assert_eq!(outcome.status, 1);
        assert_eq!(outcome.stderr, "it failed\n");
        assert!(outcome.stdout.is_empty());
    }

    #[test]
    fn bare_and_help_list_commands_and_subcommands() {
        let host = Fake::default();
        for line in ["", "help", "--help", "-h"] {
            let outcome = run(&host, line);
            assert_eq!(outcome.status, 0, "{line}");
            let text = outcome.stdout;
            assert!(text.contains("show\n  performance"), "{text}");
            assert!(text.contains("profile\n  frame-times"), "{text}");
            assert!(text.contains("Show performance"), "{text}");
        }
        assert!(run(&host, "help show").stdout.contains("performance"));
        let detail = run(&host, "help show performance").stdout;
        assert!(
            detail.contains("pulsar show performance [--verbose <bool>] [--window-ms <int>]"),
            "{detail}"
        );
        assert!(detail.contains("How long"));
        assert_eq!(run(&host, "show performance --help").stdout, detail);
        assert!(host.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn without_a_host_it_says_so() {
        let outcome = execute(None, &words("show performance"));
        assert_eq!(outcome.status, 1);
        assert!(outcome.stderr.contains("not available"));
    }

    #[test]
    fn only_the_word_pulsar_is_internal() {
        let internal = |line: &str| is_internal(&crate::parse(line).unwrap().0[0].commands[0]);
        assert!(internal("pulsar show performance"));
        assert!(internal("pulsar"));
        assert!(internal("'pulsar' help"));
        assert!(internal("X=1 pulsar help"));
        assert!(!internal("pulsarfoo show"));
        assert!(!internal("./pulsar show"));
        assert!(!internal(r"..\pulsar show"));
        assert!(!internal("Pulsar show"));
        assert!(!internal("pulsar.exe show"));
        assert!(!internal("echo pulsar"));
        assert!(!internal("command pulsar"));
        assert!(!internal("$P show"));
        assert!(internal("pul\"sar\" x"));
        assert!(!internal("pulsar$X x"));
    }

    #[test]
    fn completion_offers_commands_subcommands_and_options() {
        let host = Fake::default();
        let words = |line: &str| words(line);
        assert_eq!(
            complete_words(&host, &[], ""),
            ["fail", "help", "logs", "profile", "show"]
        );
        assert_eq!(complete_words(&host, &[], "s"), ["show"]);
        assert_eq!(complete_words(&host, &words("show"), ""), ["performance"]);
        assert_eq!(
            complete_words(&host, &words("show"), "perf"),
            ["performance"]
        );
        assert_eq!(
            complete_words(&host, &words("profile"), "fr"),
            ["frame-times"]
        );
        assert_eq!(
            complete_words(&host, &words("show performance"), ""),
            ["--help", "--verbose", "--window-ms"]
        );
        assert_eq!(
            complete_words(&host, &words("show performance"), "--w"),
            ["--window-ms"]
        );
        assert_eq!(complete_words(&host, &words("help"), "sh"), ["show"]);
        assert_eq!(
            complete_words(&host, &words("help show"), ""),
            ["performance"]
        );
        assert!(complete_words(&host, &words("nothing"), "").is_empty());
    }
}

//! Wildcards and Tab completion.

use std::collections::BTreeSet;
use std::path::Path;

use crate::builtins::BUILTINS;
use crate::exec::Shell;
use crate::internal;

fn same(a: char, b: char) -> bool {
    if cfg!(windows) {
        a.to_lowercase().eq(b.to_lowercase())
    } else {
        a == b
    }
}

#[derive(Clone, Copy)]
enum Piece {
    Literal(char),
    Any,
    Many,
}

fn matches(pattern: &[Piece], name: &[char]) -> bool {
    let (mut p, mut n) = (0, 0);
    let mut retry = None;
    while n < name.len() {
        match pattern.get(p) {
            Some(Piece::Many) => {
                retry = Some((p, n));
                p += 1;
            }
            Some(Piece::Any) => {
                p += 1;
                n += 1;
            }
            Some(Piece::Literal(c)) if same(*c, name[n]) => {
                p += 1;
                n += 1;
            }
            _ => match retry {
                Some((star, from)) => {
                    p = star + 1;
                    n = from + 1;
                    retry = Some((star, n));
                }
                None => return false,
            },
        }
    }
    pattern[p..]
        .iter()
        .all(|piece| matches!(piece, Piece::Many))
}

/// Whether `name` matches a wildcard pattern (`ls -I '*.o'`).
pub(crate) fn name_matches(pattern: &str, name: &str) -> bool {
    let pieces: Vec<Piece> = pattern
        .chars()
        .map(|c| match c {
            '*' => Piece::Many,
            '?' => Piece::Any,
            c => Piece::Literal(c),
        })
        .collect();
    matches(&pieces, &name.chars().collect::<Vec<_>>())
}

/// Paths matching `pattern`, in which `\0` marks a literal character.
pub(crate) fn glob(cwd: &Path, pattern: &str) -> Vec<String> {
    // Path segments, each with the separator that followed it.
    let mut segments: Vec<(Vec<Piece>, String)> = vec![(Vec::new(), String::new())];
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        let (c, literal) = match c {
            '\0' => (chars.next().unwrap_or('\0'), true),
            c => (c, false),
        };
        let current = segments.len() - 1;
        match c {
            // `\` is a separator only where the platform says so.
            c if std::path::is_separator(c) => {
                segments[current].1.push(c);
                segments.push((Vec::new(), String::new()));
            }
            '*' if !literal => segments[current].0.push(Piece::Many),
            '?' if !literal => segments[current].0.push(Piece::Any),
            c => segments[current].0.push(Piece::Literal(c)),
        }
    }

    let mut found = vec![String::new()];
    for (segment, separator) in segments {
        let literal: Option<String> = segment
            .iter()
            .map(|piece| match piece {
                Piece::Literal(c) => Some(*c),
                _ => None,
            })
            .collect();
        let mut next = Vec::new();
        for base in found {
            if let Some(name) = &literal {
                let path = format!("{base}{name}");
                if path.is_empty() || cwd.join(&path).exists() {
                    next.push(format!("{path}{separator}"));
                }
                continue;
            }
            let Ok(entries) = std::fs::read_dir(cwd.join(&base)) else {
                continue;
            };
            let hidden = matches!(segment.first(), Some(Piece::Literal('.')));
            let mut names: Vec<String> = entries
                .filter_map(Result::ok)
                .filter(|entry| separator.is_empty() || entry.path().is_dir())
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| hidden || !name.starts_with('.'))
                .filter(|name| matches(&segment, &name.chars().collect::<Vec<_>>()))
                .collect();
            names.sort();
            next.extend(names.iter().map(|name| format!("{base}{name}{separator}")));
        }
        found = next;
    }
    found
}

/// What Tab offers: replacements for `line[start..]`.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Completion {
    pub start: usize,
    pub candidates: Vec<String>,
}

impl Completion {
    /// The longest beginning every candidate shares.
    pub fn common_prefix(&self) -> &str {
        let Some(first) = self.candidates.first() else {
            return "";
        };
        let end = self.candidates[1..]
            .iter()
            .fold(first.len(), |end, candidate| {
                let shared = first
                    .chars()
                    .zip(candidate.chars())
                    .take_while(|(a, b)| a == b)
                    .map(|(a, _)| a.len_utf8())
                    .sum();
                end.min(shared)
            });
        &first[..end]
    }
}

fn starts_with(name: &str, prefix: &str) -> bool {
    let mut name = name.chars();
    prefix
        .chars()
        .all(|p| name.next().is_some_and(|n| same(n, p)))
}

fn command_names(shell: &Shell, prefix: &str, candidates: &mut BTreeSet<String>) {
    candidates.extend(
        BUILTINS
            .iter()
            .filter(|name| starts_with(name, prefix))
            .map(|name| name.to_string()),
    );
    let paths = shell.env_var("PATH").unwrap_or_default();
    for directory in std::env::split_paths(paths) {
        let Ok(entries) = std::fs::read_dir(directory) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !starts_with(&name, prefix) {
                continue;
            }
            if !cfg!(windows) {
                candidates.insert(name);
                continue;
            }
            let lower = name.to_ascii_lowercase();
            let extension = [".exe", ".cmd", ".bat"]
                .iter()
                .find(|extension| lower.ends_with(*extension));
            if let Some(extension) = extension {
                candidates.insert(name[..name.len() - extension.len()].to_string());
            }
        }
    }
}

fn path_names(shell: &Shell, word: &str, candidates: &mut BTreeSet<String>) {
    let word = word.trim_start_matches('"');
    let split = word.rfind(['/', '\\']).map_or(0, |index| index + 1);
    let (directory, prefix) = word.split_at(split);
    let Ok(entries) = std::fs::read_dir(shell.cwd.join(directory)) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if starts_with(&name, prefix) && (prefix.starts_with('.') || !name.starts_with('.')) {
            let slash = if entry.path().is_dir() { "/" } else { "" };
            let path = format!("{directory}{name}{slash}");
            // Quote a path the parser would split.
            candidates.insert(if path.contains(' ') {
                format!("\"{path}\"")
            } else {
                path
            });
        }
    }
}

/// The words typed after `pulsar` when the command being completed is one:
/// `before` is the line up to the word being completed. Quotes around a word
/// are dropped.
fn pulsar_words(before: &str) -> Option<Vec<String>> {
    let segment = before.rsplit(['|', ';', '&']).next().unwrap_or("");
    let mut words: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut started = false;
    for c in segment.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => current.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                started = true;
            }
            (None, ' ' | '\t') => {
                if started || !current.is_empty() {
                    words.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            (None, c) => current.push(c),
        }
    }
    if started || !current.is_empty() {
        words.push(current);
    }
    (words.first().map(String::as_str) == Some(internal::COMMAND)).then(|| words.split_off(1))
}

/// Complete the last word of `line`: a command name in command position,
/// otherwise a path.
pub fn complete(shell: &Shell, line: &str) -> Completion {
    let start = line
        .rfind([' ', '\t', '|', ';', '&', '<', '>'])
        .map_or(0, |index| index + 1);
    let word = &line[start..];
    let before = line[..start].trim_end();
    let command = before.is_empty() || before.ends_with(['|', ';', '&']);
    let mut candidates = BTreeSet::new();
    // After `pulsar` the words are the engine's commands, not paths.
    if !command {
        if let Some(typed) = pulsar_words(before) {
            let found = shell
                .internal
                .as_ref()
                .map(|host| internal::complete_words(&*host.0, &typed, word))
                .unwrap_or_default();
            return Completion {
                start,
                candidates: found,
            };
        }
    }
    if command && !word.contains(['/', '\\']) {
        if !word.is_empty() {
            command_names(shell, word, &mut candidates);
            if starts_with(internal::COMMAND, word) {
                candidates.insert(internal::COMMAND.to_owned());
            }
        }
    } else {
        path_names(shell, word, &mut candidates);
    }
    Completion {
        start,
        candidates: candidates.into_iter().collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completes_paths_and_common_prefix() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("report_a.txt"), "").unwrap();
        std::fs::write(dir.path().join("report_b.txt"), "").unwrap();
        std::fs::create_dir(dir.path().join("my dir")).unwrap();
        let shell = Shell::new(dir.path().to_path_buf());
        let completion = complete(&shell, "cat rep");
        assert_eq!(completion.start, 4);
        assert_eq!(completion.common_prefix(), "report_");
        assert_eq!(complete(&shell, "cd my").candidates, ["\"my dir/\""]);
        assert!(complete(&shell, "ec")
            .candidates
            .contains(&"echo".to_string()));
    }
}

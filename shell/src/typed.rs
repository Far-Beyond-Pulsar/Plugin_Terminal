//! `pulsar ...` typed into a real shell. A program on the character grid (a
//! shell started with `tty pwsh`, `bash` ...) reads keys itself, so the line
//! never passes through [`crate::parse`]. [`LineTracker`] follows what is
//! typed to it and, when Enter ends a line whose first word is `pulsar`, says
//! so, so the terminal can run the line here ([`run_engine_line`]) instead of
//! giving it to that shell.
//!
//! It only follows plain typing. Anything that edits the line in a way the
//! terminal cannot see (arrow keys, Tab completion, history, Alt keys) makes
//! the line unknown until the next Enter, Ctrl+C or Ctrl+U, and an unknown line
//! goes to the shell untouched.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use crate::internal::{self, HostRef};
use crate::{parse, Job, Output, Shell, Stream};

/// What a typed key or text means for the line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Typed {
    /// Give it to the program.
    Pass,
    /// Enter ended this line and its first word is `pulsar`: run it here and
    /// do not give the Enter to the program.
    Engine(String),
}

#[derive(Debug, Clone)]
pub struct LineTracker {
    line: String,
    /// Whether `line` is exactly what the program has on its prompt.
    known: bool,
}

impl Default for LineTracker {
    fn default() -> Self {
        Self {
            line: String::new(),
            known: true,
        }
    }
}

/// Whether the first command of `line` is `pulsar`.
fn is_engine_line(line: &str) -> bool {
    parse(line).ok().is_some_and(|script| {
        script
            .0
            .first()
            .and_then(|pipeline| pipeline.commands.first())
            .is_some_and(internal::is_internal)
    })
}

impl LineTracker {
    /// `input` as the terminal is about to send it: one key's bytes (`"\r"`,
    /// `"\x7f"`, an escape sequence) or typed text. `full_screen`: the program
    /// has taken the whole screen (an editor), where typing is not a prompt.
    pub fn feed(&mut self, input: &str, full_screen: bool) -> Typed {
        if full_screen {
            *self = Self::default();
            return Typed::Pass;
        }
        match input {
            "\r" | "\n" => {
                let line = std::mem::take(&mut self.line);
                let known = std::mem::replace(&mut self.known, true);
                if known && is_engine_line(&line) {
                    return Typed::Engine(line);
                }
            }
            "\x7f" | "\x08" => {
                self.line.pop();
            }
            // Cancel, kill line.
            "\x03" | "\x15" => *self = Self::default(),
            text if !text.is_empty() && text.chars().all(|c| !c.is_control()) => {
                self.line.push_str(text);
            }
            _ => self.known = false,
        }
        Typed::Pass
    }
}

#[derive(Default)]
struct Collected(Mutex<Vec<u8>>);

impl Output for Collected {
    fn write(&self, _: Stream, bytes: &[u8]) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(bytes);
    }
}

/// Run `line` in this shell, in `directory`, and return what it printed as a
/// screen wants it (lines end in CR LF) with its status. Blocks while the
/// command runs: call it off the UI thread.
pub fn run_engine_line(line: &str, directory: PathBuf, host: HostRef) -> (Vec<u8>, i32) {
    let collected = Arc::new(Collected::default());
    let status = match parse(line) {
        Err(error) => {
            collected.write(Stream::Stderr, format!("{error}\n").as_bytes());
            2
        }
        Ok(script) => {
            let mut shell = Shell::new(directory);
            shell.merge_streams = true;
            shell.internal = Some(host);
            let output: Arc<dyn Output> = collected.clone();
            shell.run(&script, &Job::new(), &output)
        }
    };
    let text = std::mem::take(&mut *collected.0.lock().unwrap_or_else(PoisonError::into_inner));
    let mut screen = Vec::with_capacity(text.len() + 8);
    for byte in text {
        match byte {
            // Already CR LF stays so.
            b'\n' if screen.last() != Some(&b'\r') => screen.extend_from_slice(b"\r\n"),
            byte => screen.push(byte),
        }
    }
    (screen, status)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::internal::{Host, Reply, Tool};

    fn feed_all(tracker: &mut LineTracker, keys: &[&str]) -> Typed {
        keys.iter()
            .map(|key| tracker.feed(key, false))
            .last()
            .unwrap()
    }

    #[test]
    fn typed_pulsar_line_is_taken_at_enter() {
        let mut tracker = LineTracker::default();
        assert_eq!(
            feed_all(&mut tracker, &["pulsar", " ", "show ", "perf", "\r"]),
            Typed::Engine("pulsar show perf".into())
        );
        // The next line starts clean.
        assert_eq!(feed_all(&mut tracker, &["ls", "\r"]), Typed::Pass);
    }

    #[test]
    fn other_lines_pass() {
        for line in ["pulsarfoo x", "./pulsar x", "echo pulsar", "cargo build"] {
            let mut tracker = LineTracker::default();
            assert_eq!(feed_all(&mut tracker, &[line, "\r"]), Typed::Pass, "{line}");
        }
    }

    #[test]
    fn backspace_and_cancel_edit_the_line() {
        let mut tracker = LineTracker::default();
        assert_eq!(
            feed_all(&mut tracker, &["pulsarx", "\x7f", " help", "\r"]),
            Typed::Engine("pulsar help".into())
        );
        assert_eq!(
            feed_all(&mut tracker, &["junk", "\x03", "pulsar help", "\r"]),
            Typed::Engine("pulsar help".into())
        );
        assert_eq!(
            feed_all(&mut tracker, &["junk", "\x15", "pulsar", "\r"]),
            Typed::Engine("pulsar".into())
        );
    }

    #[test]
    fn a_line_the_terminal_cannot_follow_goes_to_the_shell() {
        // History (up arrow), cursor keys and Tab edit the line unseen.
        for edit in ["\x1b[A", "\x1b[D", "\t", "\x1bb"] {
            let mut tracker = LineTracker::default();
            assert_eq!(
                feed_all(&mut tracker, &["pulsar help", edit, "\r"]),
                Typed::Pass,
                "{edit:?}"
            );
            // And the next line is followed again.
            assert_eq!(
                feed_all(&mut tracker, &["pulsar help", "\r"]),
                Typed::Engine("pulsar help".into())
            );
        }
    }

    #[test]
    fn typing_into_a_full_screen_program_is_not_a_prompt() {
        let mut tracker = LineTracker::default();
        tracker.feed("pulsar help", true);
        assert_eq!(tracker.feed("\r", true), Typed::Pass);
        assert_eq!(feed_all(&mut tracker, &["\r"]), Typed::Pass);
    }

    struct Fake;

    impl Host for Fake {
        fn tools(&self) -> Vec<Tool> {
            vec![Tool {
                name: "show_performance".into(),
                title: "Show performance".into(),
                description: String::new(),
                schema: serde_json::json!({"type":"object","properties":{}}),
            }]
        }

        fn call(&self, _: &str, _: &str) -> Option<Reply> {
            Some(Reply {
                text: "fps 60\nframe 16 ms\n".into(),
                is_error: false,
                structured: None,
            })
        }
    }

    #[test]
    fn the_grid_gets_plain_pretty_json_without_escapes() {
        struct Data;
        impl Host for Data {
            fn tools(&self) -> Vec<Tool> {
                vec![Tool {
                    name: "show_data".into(),
                    title: String::new(),
                    description: String::new(),
                    schema: serde_json::json!({"type":"object","properties":{}}),
                }]
            }
            fn call(&self, _: &str, _: &str) -> Option<Reply> {
                Some(Reply {
                    text: r#"{"a":1}"#.into(),
                    structured: None,
                    is_error: false,
                })
            }
        }
        let (screen, status) = run_engine_line(
            "pulsar show data",
            std::env::temp_dir(),
            HostRef(Arc::new(Data)),
        );
        assert_eq!(status, 0);
        assert_eq!(
            String::from_utf8(screen).unwrap(),
            "{\r\n  \"a\": 1\r\n}\r\n"
        );
    }

    #[test]
    fn a_taken_line_runs_here_and_prints_for_a_screen() {
        let host = HostRef(Arc::new(Fake));
        let dir = std::env::temp_dir();
        let (screen, status) =
            run_engine_line("pulsar show performance", dir.clone(), host.clone());
        assert_eq!(status, 0);
        assert_eq!(
            String::from_utf8(screen).unwrap(),
            "fps 60\r\nframe 16 ms\r\n"
        );
        let (screen, status) = run_engine_line("pulsar nope", dir.clone(), host.clone());
        assert_eq!(status, 127);
        assert!(String::from_utf8(screen).unwrap().ends_with(")\r\n"));
        let (screen, status) = run_engine_line("pulsar 'unclosed", dir, host);
        assert_eq!(status, 2);
        assert!(!screen.is_empty());
    }
}

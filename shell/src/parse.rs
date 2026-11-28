//! Command line to [`Script`]. Words keep their quoting and variable
//! references; they are expanded when the command runs, so `x=1; echo $x`
//! sees the new value.
//!
//! A backslash is a path separator on Windows, so it escapes only a quote,
//! `$` or an operator character; anywhere else it stays as typed. On Windows
//! it does not escape a space either (`ls dir\ -a` is two arguments; quote a
//! name with spaces), and `"C:\dir\"` ends at its last quote.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    /// Text as typed. `quoted` text is never a wildcard.
    Text { text: String, quoted: bool },
    /// `$NAME`, `${NAME}` or `$?`.
    Var { name: String, quoted: bool },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Word(pub Vec<Part>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Redirect {
    /// `< file`
    Input(Word),
    /// `> file`, `>> file`
    Stdout { to: Word, append: bool },
    /// `2> file`, `2>> file`
    Stderr { to: Word, append: bool },
    /// `2>&1`
    StderrToStdout,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Command {
    /// Leading `NAME=value` words.
    pub assigns: Vec<(String, Word)>,
    pub words: Vec<Word>,
    pub redirects: Vec<Redirect>,
}

/// When a pipeline runs, given the status of the one before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    Always,
    IfSucceeded,
    IfFailed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pipeline {
    pub when: When,
    pub commands: Vec<Command>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Script(pub Vec<Pipeline>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    UnclosedQuote(char),
    UnclosedBrace,
    MissingCommand(&'static str),
    MissingTarget(&'static str),
    Unsupported(&'static str),
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnclosedQuote(quote) => write!(f, "missing closing {quote}"),
            Self::UnclosedBrace => write!(f, "missing closing }} after ${{"),
            Self::MissingCommand(operator) => write!(f, "expected a command next to `{operator}`"),
            Self::MissingTarget(operator) => write!(f, "expected a file name after `{operator}`"),
            Self::Unsupported(what) => write!(f, "{what} is not supported"),
        }
    }
}

impl std::error::Error for ParseError {}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Word(Word),
    Op(&'static str),
}

const ESCAPABLE: &str = if cfg!(windows) {
    "\"'$|&;<>"
} else {
    "\"'$ |&;<>"
};

struct Lexer<'a> {
    chars: std::iter::Peekable<std::str::Chars<'a>>,
    tokens: Vec<Token>,
    word: Vec<Part>,
    text: String,
    quoted: bool,
}

impl Lexer<'_> {
    fn flush_text(&mut self) {
        if !self.text.is_empty() {
            self.word.push(Part::Text {
                text: std::mem::take(&mut self.text),
                quoted: self.quoted,
            });
        }
    }

    fn push(&mut self, c: char, quoted: bool) {
        if self.quoted != quoted {
            self.flush_text();
            self.quoted = quoted;
        }
        self.text.push(c);
    }

    fn end_word(&mut self) {
        self.flush_text();
        if !self.word.is_empty() {
            let word = Word(std::mem::take(&mut self.word));
            self.tokens.push(Token::Word(word));
        }
    }

    fn op(&mut self, op: &'static str) {
        self.end_word();
        self.tokens.push(Token::Op(op));
    }

    fn eat(&mut self, c: char) -> bool {
        self.chars.next_if_eq(&c).is_some()
    }

    /// Whether the quote next in line ends a word, so that on Windows the
    /// backslash before it is the end of a path rather than an escape.
    fn quote_ends_word(&self) -> bool {
        let mut ahead = self.chars.clone();
        cfg!(windows)
            && ahead.next() == Some('"')
            && ahead
                .clone()
                .next()
                .is_none_or(|c| " 	;|&<>".contains(c))
            // An escaped quote leaves an odd number after it.
            && ahead.filter(|c| *c == '"').count() % 2 == 0
    }

    /// The reference after a `$`; a `$` followed by no name stays text.
    fn variable(&mut self, quoted: bool) -> Result<(), ParseError> {
        let mut name = String::new();
        if self.eat('{') {
            loop {
                match self.chars.next() {
                    Some('}') => break,
                    Some(c) => name.push(c),
                    None => return Err(ParseError::UnclosedBrace),
                }
            }
        } else if self.eat('?') {
            name.push('?');
        } else if self.chars.peek() == Some(&'(') {
            return Err(ParseError::Unsupported("command substitution `$(...)`"));
        } else {
            while let Some(c) = self
                .chars
                .next_if(|c| c.is_ascii_alphanumeric() || *c == '_')
            {
                name.push(c);
            }
        }
        if name.is_empty() {
            self.push('$', quoted);
        } else {
            self.flush_text();
            self.word.push(Part::Var { name, quoted });
        }
        Ok(())
    }

    fn quoted_text(&mut self, quote: char) -> Result<(), ParseError> {
        // An empty pair of quotes is still a word.
        self.flush_text();
        let before = self.word.len();
        self.quoted = true;
        loop {
            let c = self.chars.next().ok_or(ParseError::UnclosedQuote(quote))?;
            match c {
                c if c == quote => break,
                '\\' if quote == '"' && self.quote_ends_word() => self.push('\\', true),
                '\\' if quote == '"' => match self.chars.next_if(|c| *c == '"' || *c == '$') {
                    Some(escaped) => self.push(escaped, true),
                    None => self.push('\\', true),
                },
                '$' if quote == '"' => self.variable(true)?,
                c => self.push(c, true),
            }
        }
        self.flush_text();
        if self.word.len() == before {
            self.word.push(Part::Text {
                text: String::new(),
                quoted: true,
            });
        }
        Ok(())
    }

    fn run(mut self) -> Result<Vec<Token>, ParseError> {
        while let Some(c) = self.chars.next() {
            match c {
                ' ' | '\t' | '\r' => self.end_word(),
                '\n' | ';' => self.op(";"),
                '#' if self.word.is_empty() && self.text.is_empty() => break,
                '\'' | '"' => self.quoted_text(c)?,
                '$' => self.variable(false)?,
                '\\' => match self.chars.next_if(|c| ESCAPABLE.contains(*c)) {
                    Some(escaped) => self.push(escaped, true),
                    None => self.push('\\', false),
                },
                '|' => {
                    let op = if self.eat('|') { "||" } else { "|" };
                    self.op(op);
                }
                '&' => {
                    if !self.eat('&') {
                        return Err(ParseError::Unsupported("background jobs (`&`)"));
                    }
                    self.op("&&");
                }
                '<' => self.op("<"),
                '>' => {
                    // `2>` only when the 2 stands alone before the `>`.
                    let stderr = self.word.is_empty() && !self.quoted && self.text == "2";
                    if stderr {
                        self.text.clear();
                    }
                    let append = self.eat('>');
                    if stderr && !append && self.eat('&') {
                        if !self.eat('1') {
                            return Err(ParseError::Unsupported("this redirection"));
                        }
                        self.op("2>&1");
                    } else {
                        self.op(match (stderr, append) {
                            (false, false) => ">",
                            (false, true) => ">>",
                            (true, false) => "2>",
                            (true, true) => "2>>",
                        });
                    }
                }
                c => self.push(c, false),
            }
        }
        self.end_word();
        Ok(self.tokens)
    }
}

/// `NAME=value` as an assignment, when the word starts with an unquoted name.
fn assignment(word: &Word) -> Option<(String, Word)> {
    let Some(Part::Text {
        text,
        quoted: false,
    }) = word.0.first()
    else {
        return None;
    };
    let (name, rest) = text.split_once('=')?;
    let valid = name
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !valid {
        return None;
    }
    let mut parts = word.0[1..].to_vec();
    if !rest.is_empty() {
        parts.insert(
            0,
            Part::Text {
                text: rest.to_string(),
                quoted: false,
            },
        );
    }
    Some((name.to_string(), Word(parts)))
}

pub fn parse(line: &str) -> Result<Script, ParseError> {
    let tokens = Lexer {
        chars: line.chars().peekable(),
        tokens: Vec::new(),
        word: Vec::new(),
        text: String::new(),
        quoted: false,
    }
    .run()?;

    let mut script = Script::default();
    let mut when = When::Always;
    let mut commands = Vec::new();
    let mut command = Command::default();
    let is_empty = |command: &Command| *command == Command::default();
    let mut tokens = tokens.into_iter();

    while let Some(token) = tokens.next() {
        match token {
            Token::Word(word) => match assignment(&word) {
                Some(assign) if command.words.is_empty() => command.assigns.push(assign),
                _ => command.words.push(word),
            },
            Token::Op("2>&1") => command.redirects.push(Redirect::StderrToStdout),
            Token::Op(op @ ("<" | ">" | ">>" | "2>" | "2>>")) => {
                let Some(Token::Word(to)) = tokens.next() else {
                    return Err(ParseError::MissingTarget(op));
                };
                command.redirects.push(match op {
                    "<" => Redirect::Input(to),
                    ">" => Redirect::Stdout { to, append: false },
                    ">>" => Redirect::Stdout { to, append: true },
                    "2>" => Redirect::Stderr { to, append: false },
                    _ => Redirect::Stderr { to, append: true },
                });
            }
            Token::Op("|") => {
                if is_empty(&command) {
                    return Err(ParseError::MissingCommand("|"));
                }
                commands.push(std::mem::take(&mut command));
            }
            Token::Op(op) => {
                if is_empty(&command) {
                    // A stray `;` or a blank line is nothing to run.
                    if op == ";" && commands.is_empty() && when == When::Always {
                        continue;
                    }
                    return Err(ParseError::MissingCommand(op));
                }
                commands.push(std::mem::take(&mut command));
                script.0.push(Pipeline {
                    when,
                    commands: std::mem::take(&mut commands),
                });
                when = match op {
                    "&&" => When::IfSucceeded,
                    "||" => When::IfFailed,
                    _ => When::Always,
                };
            }
        }
    }

    if !is_empty(&command) {
        commands.push(command);
        script.0.push(Pipeline { when, commands });
    } else if !commands.is_empty() {
        return Err(ParseError::MissingCommand("|"));
    } else if when != When::Always {
        return Err(ParseError::MissingCommand(if when == When::IfSucceeded {
            "&&"
        } else {
            "||"
        }));
    }
    Ok(script)
}

/// Programs that draw the whole screen or read keys one at a time. They need
/// a real terminal, so the UI runs them on its character grid.
const FULL_SCREEN: &[&str] = &[
    "vim", "nvim", "vi", "nano", "emacs", "hx", "less", "more", "top", "htop", "btop", "ssh",
    "tmux", "screen", "lazygit", "fzf", "man", "claude",
];

/// Programs that open a prompt of their own when started with no arguments.
const REPLS: &[&str] = &[
    "python",
    "python3",
    "py",
    "node",
    "irb",
    "ghci",
    "sqlite3",
    "psql",
    "mysql",
    "pwsh",
    "powershell",
    "cmd",
    "bash",
    "sh",
    "zsh",
    "wsl",
];

/// Whether `script` is one program that needs a real terminal; returns its
/// words when it does. `tty <program> ...` asks for one explicitly.
pub fn full_screen_words(script: &Script) -> Option<Vec<Word>> {
    let [pipeline] = script.0.as_slice() else {
        return None;
    };
    let [command] = pipeline.commands.as_slice() else {
        return None;
    };
    if !command.redirects.is_empty() {
        return None;
    }
    let Some(Part::Text { text, .. }) = command.words.first()?.0.first() else {
        return None;
    };
    if text == "tty" {
        return (command.words.len() > 1).then(|| command.words[1..].to_vec());
    }
    let name = text.rsplit(['/', '\\']).next().unwrap_or(text);
    let name = name.strip_suffix(".exe").unwrap_or(name);
    let needs = FULL_SCREEN.contains(&name) || (REPLS.contains(&name) && command.words.len() == 1);
    needs.then(|| command.words.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<String> {
        parse(line).unwrap().0[0].commands[0]
            .words
            .iter()
            .map(|word| {
                word.0
                    .iter()
                    .map(|part| match part {
                        Part::Text { text, .. } => text.clone(),
                        Part::Var { name, .. } => format!("<{name}>"),
                    })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn quotes_and_windows_paths() {
        assert_eq!(
            words(r#"cat C:\Users\me\a.txt "two words" 'a $b' """#),
            ["cat", r"C:\Users\me\a.txt", "two words", "a $b", ""]
        );
        if cfg!(windows) {
            assert_eq!(
                words(r#"ls ..\ -a "C:\x\" y"#),
                ["ls", r"..\", "-a", r"C:\x\", "y"]
            );
            assert_eq!(
                words(r#"echo "say \"hi\" now""#),
                ["echo", r#"say "hi" now"#]
            );
        } else {
            assert_eq!(words(r"x\ y"), ["x y"]);
        }
        assert_eq!(
            words(r#"echo "hi $USER" ${A}b $ \$x"#),
            ["echo", "hi <USER>", "<A>b", "$", "$x"]
        );
    }

    #[test]
    fn pipelines_lists_and_redirects() {
        let script = parse("A=1 a -x | b >out 2>&1 && c 2> err; d || e").unwrap();
        let whens: Vec<_> = script.0.iter().map(|p| p.when).collect();
        assert_eq!(
            whens,
            [
                When::Always,
                When::IfSucceeded,
                When::Always,
                When::IfFailed
            ]
        );
        let first = &script.0[0].commands;
        assert_eq!(first[0].assigns[0].0, "A");
        assert_eq!(first[1].redirects.len(), 2);
        assert!(matches!(
            script.0[1].commands[0].redirects[0],
            Redirect::Stderr { append: false, .. }
        ));
        assert_eq!(words("echo a2>f"), ["echo", "a2"]);
    }

    #[test]
    fn errors() {
        assert_eq!(parse("echo 'a"), Err(ParseError::UnclosedQuote('\'')));
        assert!(parse("a |").is_err());
        assert!(parse("| a").is_err());
        assert!(parse("a &&").is_err());
        assert!(parse("a >").is_err());
        assert!(parse("a &").is_err());
        assert_eq!(parse("  ;; # note").unwrap(), Script::default());
    }

    #[test]
    fn full_screen_programs() {
        let needs = |line| full_screen_words(&parse(line).unwrap()).is_some();
        assert!(needs("vim a.rs"));
        assert!(needs("python"));
        assert!(needs("tty cargo run"));
        assert!(!needs("python build.py"));
        assert!(!needs("cargo build"));
        assert!(!needs("less a | head"));
    }
}

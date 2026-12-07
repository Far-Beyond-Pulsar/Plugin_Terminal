//! The terminal's own shell. It parses a command line, runs common commands in
//! this process (no program to start) and starts everything else directly,
//! without handing the line to PowerShell, cmd or bash. It knows no UI: output
//! arrives as bytes on an [`Output`], which [`ansi::AnsiBuffer`] turns into
//! styled lines.

// The shell works on the machine's own disk, never the project's virtual file
// system: the programs it starts see only the local disk, and its own commands
// must see the same files they do.
#![allow(clippy::disallowed_methods)]

pub mod ansi;
mod builtins;
pub mod complete;
mod exec;
pub mod format;
mod help;
pub mod internal;
mod ls;
mod navigate;
pub mod parse;
pub mod table;
pub mod typed;

pub use builtins::BUILTINS;
pub use exec::{Job, Output, Shell, Stream};
pub use format::{Format, Highlighter, HighlighterRef, Span};
pub use internal::{Host, HostRef, Reply, Tool};
pub use parse::{parse, ParseError, Script};

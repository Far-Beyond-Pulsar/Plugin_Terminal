//! `ls`, with GNU coreutils' options. A file the system will not describe is
//! still listed, and an unreadable directory is reported without ending the
//! listing.

mod entry;
mod options;
mod render;

use std::fs;
use std::io::{self, BufWriter, Write};
use std::path::Path;

use crate::builtins::{Io, Outcome};
use crate::exec::Shell;
use entry::Entry;
use options::{Format, Hidden, Options, When, HELP};
use render::Style;

/// A name matched against an `-I` or `--hide` pattern.
fn matches(pattern: &str, name: &str) -> bool {
    crate::complete::name_matches(pattern, name)
}

fn listed(name: &str, options: &Options) -> bool {
    if options.hidden == Hidden::Skip {
        if name.starts_with('.') || options.hide.iter().any(|p| matches(p, name)) {
            return false;
        }
    }
    !(options.ignore_backups && name.ends_with('~'))
        && !options.ignore.iter().any(|p| matches(p, name))
}

struct Listing<'a> {
    style: Style<'a>,
    io: &'a Io,
    /// Problems, reported after what could be listed.
    errors: Vec<String>,
    /// 1 for a problem inside a directory, 2 for a bad operand.
    status: i32,
    wrote: bool,
}

impl Listing<'_> {
    fn fail(&mut self, path: &str, error: &io::Error, status: i32) {
        self.errors
            .push(format!("ls: cannot access '{path}': {error}"));
        self.status = self.status.max(status);
    }

    fn metadata(&self, path: &Path, follow: bool) -> io::Result<fs::Metadata> {
        if follow {
            // A broken link is still listed, as a link.
            fs::metadata(path).or_else(|_| fs::symlink_metadata(path))
        } else {
            fs::symlink_metadata(path)
        }
    }

    fn read(&mut self, path: &Path, label: &str, status: i32) -> Option<Vec<Entry>> {
        let options = self.style.options;
        let directory = match fs::read_dir(path) {
            Ok(directory) => directory,
            Err(error) => {
                self.fail(label, &error, status);
                return None;
            }
        };
        let mut entries = Vec::new();
        if options.hidden == Hidden::All {
            for name in [".", ".."] {
                let path = path.join(name);
                let metadata = fs::metadata(&path).ok();
                entries.push(Entry::new(name.into(), path, metadata));
            }
        }
        for entry in directory {
            if self.io.job.cancelled() {
                break;
            }
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    self.fail(label, &error, 1);
                    continue;
                }
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            if !listed(&name, options) {
                continue;
            }
            // `DirEntry::metadata` does not follow links, and on Windows the
            // listing already carries it.
            let metadata = if options.follow {
                self.metadata(&entry.path(), true)
            } else {
                entry.metadata()
            };
            entries.push(Entry::new(name, entry.path(), metadata.ok()));
        }
        entry::sort(&mut entries, options);
        Some(entries)
    }

    /// List one directory and, with `-R`, those inside it.
    fn directory(
        &mut self,
        path: &Path,
        label: String,
        titled: bool,
        status: i32,
        out: &mut dyn Write,
    ) -> io::Result<()> {
        let mut pending = vec![(path.to_path_buf(), label, status)];
        while let Some((path, label, status)) = pending.pop() {
            if self.io.job.cancelled() {
                break;
            }
            let Some(entries) = self.read(&path, &label, status) else {
                continue;
            };
            if titled {
                if self.wrote {
                    writeln!(out)?;
                }
                writeln!(out, "{label}:")?;
            }
            self.style.total(&entries, out)?;
            self.style.write(&entries, out)?;
            self.wrote = true;
            if !self.style.options.recursive {
                continue;
            }
            let separator = if label.ends_with(['/', '\\']) {
                ""
            } else {
                "/"
            };
            // Links to directories are not entered, so this always ends.
            let inside = entries
                .iter()
                .rev()
                .filter(|e| e.name != "." && e.name != "..")
                .filter(|e| {
                    e.is_directory() && fs::symlink_metadata(&e.path).is_ok_and(|m| !m.is_symlink())
                });
            for entry in inside {
                let label = format!("{label}{separator}{}", entry.name);
                pending.push((entry.path.clone(), label, 1));
            }
        }
        Ok(())
    }
}

/// The line width: `-w`, else `COLUMNS`, else the terminal's.
fn line_width(shell: &Shell, options: &Options) -> usize {
    options
        .width
        .or_else(|| shell.var("COLUMNS").and_then(|value| value.parse().ok()))
        .unwrap_or(shell.columns)
}

pub(crate) fn run(shell: &Shell, args: &[String], io: &mut Io) -> Outcome {
    let (options, mut operands) = match options::parse(args) {
        Ok(parsed) => parsed,
        Err(message) => {
            writeln!(io.stderr, "ls: {message}")?;
            return Ok(2);
        }
    };
    if options.help {
        io.stdout.write_all(HELP.as_bytes())?;
        return Ok(0);
    }
    if operands.is_empty() {
        operands.push(".");
    }
    let terminal = io.color;
    let style = Style {
        options: &options,
        format: options.format.unwrap_or(if terminal {
            Format::Columns
        } else {
            Format::OnePerLine
        }),
        color: match options.color {
            When::Always => true,
            When::Never => false,
            When::Auto => terminal,
        },
        width: line_width(shell, &options),
    };

    let mut out = BufWriter::new(Vec::new());
    let mut listing = Listing {
        style,
        io,
        errors: Vec::new(),
        status: 0,
        wrote: false,
    };
    let mut files = Vec::new();
    let mut directories = Vec::new();
    let long = listing.style.format == Format::Long;
    for operand in &operands {
        let path = shell.resolve(operand);
        // A link named on the command line is followed to a directory unless
        // the listing is about the link itself.
        let follow = options.follow
            || options.follow_operands
            || !(long || options.directory || options.indicator == options::Indicator::Classify)
            || operand.ends_with(['/', '\\']);
        match listing.metadata(&path, follow) {
            Ok(metadata) => {
                let enter = metadata.is_dir() && !options.directory;
                let entry = Entry::new(operand.to_string(), path, Some(metadata));
                if enter {
                    directories.push(entry);
                } else {
                    files.push(entry);
                }
            }
            Err(error) => listing.fail(operand, &error, 2),
        }
    }

    entry::sort(&mut files, &options);
    if !files.is_empty() {
        listing.style.write(&files, &mut out)?;
        listing.wrote = true;
    }
    entry::sort(&mut directories, &options);
    let titled = options.recursive || operands.len() > 1;
    for directory in directories {
        listing.directory(&directory.path, directory.name, titled, 2, &mut out)?;
    }
    let (errors, status) = (listing.errors, listing.status);
    let listed = out.into_inner().map_err(|error| error.into_error())?;
    for error in errors {
        writeln!(io.stderr, "{error}")?;
    }
    io.stdout.write_all(&listed)?;
    Ok(status)
}

//! The commands that run in this process. They start no program, so they
//! answer immediately and behave the same on every platform. Only the common
//! options exist; an unknown one is an error, and `command <name>` runs the
//! system's program instead.

use std::fs;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::exec::{Job, Shell, Sink, Source};
use crate::navigate;

pub const BUILTINS: &[&str] = &[
    "cat", "cd", "clear", "cp", "dirs", "echo", "env", "exit", "export", "false", "grep", "head",
    "help", "history", "ls", "mkdir", "mv", "popd", "pushd", "pwd", "rm", "sleep", "tail", "touch",
    "true", "unset", "wc", "which",
];

pub(crate) fn is_builtin(name: &str) -> bool {
    BUILTINS.contains(&name)
}

/// Whether the command reads standard input when given these arguments.
pub(crate) fn reads_input(args: &[String]) -> bool {
    let operands = args[1..].iter().filter(|a| !a.starts_with('-')).count();
    match args[0].as_str() {
        "cat" | "head" | "tail" | "wc" => operands == 0,
        "grep" => operands <= 1 && !args.iter().any(|a| a.starts_with('-') && a.contains('r')),
        _ => false,
    }
}

pub(crate) struct Io {
    pub stdin: Option<Source>,
    pub stdout: Sink,
    pub stderr: Sink,
    pub color: bool,
    pub job: Arc<Job>,
}

pub(crate) type Outcome = Result<i32, Box<dyn std::error::Error>>;

pub(crate) fn run(shell: &mut Shell, args: &[String], io: &mut Io) -> i32 {
    let name = args[0].as_str();
    match dispatch(shell, name, &args[1..], io) {
        Ok(status) => status,
        Err(error) => {
            // The next stage stopped reading (`cat big | head`).
            let closed = error
                .downcast_ref::<io::Error>()
                .is_some_and(|e| e.kind() == io::ErrorKind::BrokenPipe);
            if closed {
                return 0;
            }
            // Nowhere left to report a failure to write to stderr.
            let _ = writeln!(io.stderr, "{name}: {error}");
            1
        }
    }
}

/// Split leading-dash options from operands. `--` ends the options.
fn options<'a>(args: &'a [String], known: &str) -> Result<(String, Vec<&'a str>), String> {
    let mut flags = String::new();
    let mut operands = Vec::new();
    let mut ended = false;
    for arg in args {
        match arg.strip_prefix('-') {
            _ if ended => operands.push(arg.as_str()),
            Some("-") => ended = true,
            Some(rest) if !rest.is_empty() => {
                if let Some(bad) = rest.chars().find(|c| !known.contains(*c)) {
                    return Err(format!(
                        "unknown option -{bad} (`command` before the name runs the system's program)"
                    ));
                }
                flags.push_str(rest);
            }
            _ => operands.push(arg.as_str()),
        }
    }
    Ok((flags, operands))
}

fn dispatch(shell: &mut Shell, name: &str, args: &[String], io: &mut Io) -> Outcome {
    match name {
        "true" => Ok(0),
        "false" => Ok(1),
        "pwd" => {
            let (flags, _) = options(args, "LP")?;
            if flags.ends_with('P') {
                writeln!(
                    io.stdout,
                    "{}",
                    std::fs::canonicalize(&shell.cwd)?.display()
                )?;
                return Ok(0);
            }
            writeln!(io.stdout, "{}", shell.cwd.display())?;
            Ok(0)
        }
        "cd" => navigate::cd(shell, args, io),
        "pushd" => navigate::pushd(shell, args, io),
        "popd" => navigate::popd(shell, args, io),
        "dirs" => navigate::dirs(shell, args, io),
        "echo" => echo(args, io),
        "ls" => crate::ls::run(shell, args, io),
        "cat" => cat(shell, args, io),
        "grep" => grep(shell, args, io),
        "head" => head_tail(shell, args, io, false),
        "tail" => head_tail(shell, args, io, true),
        "wc" => wc(shell, args, io),
        "mkdir" => mkdir(shell, args),
        "touch" => touch(shell, args),
        "rm" => rm(shell, args),
        "cp" => copy_or_move(shell, args, false),
        "mv" => copy_or_move(shell, args, true),
        "env" => {
            for (key, value) in &shell.env {
                writeln!(io.stdout, "{key}={value}")?;
            }
            Ok(0)
        }
        "export" => export(shell, args),
        "unset" => {
            for key in args {
                shell.vars.remove(key);
                shell.env.remove(key);
            }
            Ok(0)
        }
        "which" => which(shell, args, io),
        "history" => {
            for (index, line) in shell.history.iter().enumerate() {
                writeln!(io.stdout, "{:5}  {line}", index + 1)?;
            }
            Ok(0)
        }
        "sleep" => sleep(args, io),
        // `AnsiBuffer` reports this sequence and the UI drops its blocks.
        "clear" => {
            io.stdout.write_all(b"\x1b[3J")?;
            Ok(0)
        }
        "exit" => {
            shell.exited = true;
            Ok(args.first().map_or(Ok(shell.last_status), |a| a.parse())?)
        }
        "help" => {
            writeln!(io.stdout, "Built in: {}", BUILTINS.join(" "))?;
            writeln!(
                io.stdout,
                "Syntax: |  &&  ||  ;  >  >>  <  2>  2>&1  $VAR  ~  *  ?"
            )?;
            writeln!(
                io.stdout,
                "`ls --help` and `cd --help` list their options. `command ls` runs the system's ls.\n\
                 `tty <program>` runs one on the character grid.\n\
                 `pulsar help` lists the engine's commands (`pulsar show performance`)."
            )?;
            Ok(0)
        }
        _ => Err("not a builtin".into()),
    }
}

fn required(paths: Vec<&str>) -> Result<Vec<&str>, &'static str> {
    if paths.is_empty() {
        Err("missing operand")
    } else {
        Ok(paths)
    }
}

fn at(path: &Path, error: io::Error) -> String {
    format!("{}: {error}", path.display())
}

fn mkdir(shell: &Shell, args: &[String]) -> Outcome {
    let (flags, paths) = options(args, "p")?;
    for path in required(paths)? {
        let path = shell.resolve(path);
        if flags.contains('p') {
            fs::create_dir_all(&path)
        } else {
            fs::create_dir(&path)
        }
        .map_err(|e| at(&path, e))?;
    }
    Ok(0)
}

fn touch(shell: &Shell, args: &[String]) -> Outcome {
    for path in required(options(args, "")?.1)? {
        let path = shell.resolve(path);
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .and_then(|file| file.set_modified(std::time::SystemTime::now()))
            .map_err(|e| at(&path, e))?;
    }
    Ok(0)
}

fn export(shell: &mut Shell, args: &[String]) -> Outcome {
    for arg in args {
        match arg.split_once('=') {
            Some((key, value)) => {
                shell.vars.remove(key);
                shell.env.insert(key.into(), value.into());
            }
            None => {
                if let Some(value) = shell.vars.remove(arg) {
                    shell.env.insert(arg.clone(), value);
                }
            }
        }
    }
    Ok(0)
}

fn which(shell: &Shell, args: &[String], io: &mut Io) -> Outcome {
    let mut status = 0;
    for name in args {
        if is_builtin(name) {
            writeln!(io.stdout, "{name}: built into the shell")?;
        } else if let Some(path) = shell.find_program(name) {
            writeln!(io.stdout, "{}", path.display())?;
        } else {
            writeln!(io.stderr, "{name}: not found")?;
            status = 1;
        }
    }
    Ok(status)
}

fn sleep(args: &[String], io: &Io) -> Outcome {
    let seconds: f64 = args.first().ok_or("how many seconds?")?.parse()?;
    let end = std::time::Instant::now() + std::time::Duration::try_from_secs_f64(seconds)?;
    while !io.job.cancelled() {
        let left = end.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            break;
        }
        std::thread::sleep(left.min(std::time::Duration::from_millis(20)));
    }
    Ok(0)
}

fn echo(args: &[String], io: &mut Io) -> Outcome {
    let newline = args.first().is_none_or(|a| a != "-n");
    let mut line = args[usize::from(!newline)..].join(" ");
    if newline {
        line.push('\n');
    }
    io.stdout.write_all(line.as_bytes())?;
    Ok(0)
}

/// Call `each` with every input named by `paths`, or standard input if none.
fn inputs(
    shell: &Shell,
    paths: &[&str],
    io: &mut Io,
    mut each: impl FnMut(&str, &mut dyn Read, &mut Sink, &Job) -> io::Result<()>,
) -> Outcome {
    if paths.is_empty() {
        if let Some(mut stdin) = io.stdin.take() {
            each("", &mut stdin, &mut io.stdout, &io.job)?;
        }
        return Ok(0);
    }
    let mut status = 0;
    for operand in paths {
        let path = shell.resolve(operand);
        match fs::File::open(&path) {
            Ok(mut file) => each(operand, &mut file, &mut io.stdout, &io.job)?,
            Err(error) => {
                writeln!(io.stderr, "{}", at(&path, error))?;
                status = 1;
            }
        }
    }
    Ok(status)
}

fn cat(shell: &Shell, args: &[String], io: &mut Io) -> Outcome {
    let (_, paths) = options(args, "")?;
    inputs(shell, &paths, io, |_, input, out, job| {
        let mut buffer = vec![0; 64 * 1024];
        while !job.cancelled() {
            let read = input.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            out.write_all(&buffer[..read])?;
        }
        Ok(())
    })
}

/// Call `each` with every line, without its newline, until it returns false.
fn lines(
    input: &mut dyn Read,
    job: &Job,
    mut each: impl FnMut(&[u8]) -> io::Result<bool>,
) -> io::Result<()> {
    let mut reader = BufReader::with_capacity(64 * 1024, input);
    let mut line = Vec::new();
    while !job.cancelled() {
        line.clear();
        if reader.read_until(b'\n', &mut line)? == 0 {
            break;
        }
        let text = line.strip_suffix(b"\n").unwrap_or(&line);
        if !each(text.strip_suffix(b"\r").unwrap_or(text))? {
            break;
        }
    }
    Ok(())
}

/// Files under `path`, skipping hidden directories, `target` and links.
fn walk(path: &Path, job: &Job, files: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(path)? {
        if job.cancelled() {
            break;
        }
        let entry = entry?;
        let kind = entry.file_type()?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if kind.is_dir() && !name.starts_with('.') && name != "target" {
            // An unreadable directory does not stop the search.
            let _ = walk(&entry.path(), job, files);
        } else if kind.is_file() {
            files.push(entry.path());
        }
    }
    Ok(())
}

/// The files a recursive search reads, as paths relative to the shell.
fn searched_files(shell: &Shell, roots: &[&str], job: &Job) -> Result<Vec<String>, String> {
    let mut files = Vec::new();
    for root in if roots.is_empty() { &["."] } else { roots } {
        let root = shell.resolve(root);
        if root.is_file() {
            files.push(root);
        } else {
            walk(&root, job, &mut files).map_err(|e| at(&root, e))?;
        }
    }
    Ok(files
        .iter()
        .map(|file| {
            let relative = file.strip_prefix(&shell.cwd).unwrap_or(file);
            let relative = relative.strip_prefix(".").unwrap_or(relative);
            relative.display().to_string()
        })
        .collect())
}

struct Search {
    regex: regex::bytes::Regex,
    flags: String,
    titled: bool,
    color: bool,
}

impl Search {
    fn has(&self, flag: char) -> bool {
        self.flags.contains(flag)
    }

    fn print(
        &self,
        out: &mut impl Write,
        name: &str,
        number: usize,
        line: &[u8],
    ) -> io::Result<()> {
        if self.titled {
            write!(out, "{name}:")?;
        }
        if self.has('n') {
            write!(out, "{number}:")?;
        }
        let mut end = 0;
        if self.color && !self.has('v') {
            for found in self.regex.find_iter(line).filter(|m| !m.is_empty()) {
                out.write_all(&line[end..found.start()])?;
                out.write_all(b"\x1b[1;31m")?;
                out.write_all(found.as_bytes())?;
                out.write_all(b"\x1b[0m")?;
                end = found.end();
            }
        }
        out.write_all(&line[end..])?;
        out.write_all(b"\n")
    }

    /// Search one input; returns the number of selected lines.
    fn input(
        &self,
        name: &str,
        input: &mut dyn Read,
        out: &mut Sink,
        job: &Job,
    ) -> io::Result<usize> {
        let mut out = BufWriter::new(out);
        let mut count = 0;
        let mut number = 0;
        lines(input, job, |line| {
            number += 1;
            // A recursive search skips binary files.
            if self.has('r') && line.contains(&0) {
                return Ok(false);
            }
            if self.regex.is_match(line) == self.has('v') {
                return Ok(true);
            }
            count += 1;
            if !self.has('c') {
                self.print(&mut out, name, number, line)?;
                // Typed or live input shows each match as it arrives.
                if name.is_empty() {
                    out.flush()?;
                }
            }
            Ok(true)
        })?;
        if self.has('c') {
            if self.titled {
                write!(out, "{name}:")?;
            }
            writeln!(out, "{count}")?;
        }
        out.flush()?;
        Ok(count)
    }
}

fn grep(shell: &Shell, args: &[String], io: &mut Io) -> Outcome {
    let (flags, mut operands) = options(args, "invcrF")?;
    if operands.is_empty() {
        return Err("missing pattern".into());
    }
    let pattern = operands.remove(0);
    let pattern = if flags.contains('F') {
        regex::escape(pattern)
    } else {
        pattern.to_string()
    };
    let regex = regex::bytes::RegexBuilder::new(&pattern)
        .case_insensitive(flags.contains('i'))
        .build()?;

    let found;
    let mut paths = operands;
    let recursive = flags.contains('r');
    if recursive {
        found = searched_files(shell, &paths, &io.job)?;
        paths = found.iter().map(String::as_str).collect();
        // A search with no files must not wait on typed input.
        if paths.is_empty() {
            return Ok(1);
        }
    }
    let search = Search {
        regex,
        titled: recursive || paths.len() > 1,
        color: io.color,
        flags,
    };
    let mut matched = false;
    let status = inputs(shell, &paths, io, |name, input, out, job| {
        matched |= search.input(name, input, out, job)? > 0;
        Ok(())
    })?;
    Ok(if status != 0 { 2 } else { i32::from(!matched) })
}

fn head_tail(shell: &Shell, args: &[String], io: &mut Io, tail: bool) -> Outcome {
    let mut count = 10usize;
    let mut paths = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "-n" {
            count = args.next().ok_or("-n needs a number")?.parse()?;
        } else if let Some(number) = arg.strip_prefix('-') {
            count = number.strip_prefix('n').unwrap_or(number).parse()?;
        } else {
            paths.push(arg.as_str());
        }
    }
    inputs(shell, &paths, io, |_, input, out, job| {
        if count == 0 {
            return Ok(());
        }
        let mut kept = std::collections::VecDeque::new();
        let mut seen = 0;
        lines(input, job, |line| {
            if tail {
                if kept.len() == count {
                    kept.pop_front();
                }
                kept.push_back(line.to_vec());
                return Ok(true);
            }
            out.write_all(line)?;
            out.write_all(b"\n")?;
            seen += 1;
            Ok(seen < count)
        })?;
        for line in kept {
            out.write_all(&line)?;
            out.write_all(b"\n")?;
        }
        Ok(())
    })
}

fn wc(shell: &Shell, args: &[String], io: &mut Io) -> Outcome {
    let (flags, paths) = options(args, "lwc")?;
    inputs(shell, &paths, io, |name, input, out, job| {
        let (mut newlines, mut words, mut bytes) = (0u64, 0u64, 0u64);
        let mut in_word = false;
        let mut buffer = vec![0; 64 * 1024];
        while !job.cancelled() {
            let read = input.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            bytes += read as u64;
            for byte in &buffer[..read] {
                newlines += u64::from(*byte == b'\n');
                let space = byte.is_ascii_whitespace();
                words += u64::from(!space && !in_word);
                in_word = !space;
            }
        }
        let fields: Vec<String> = [('l', newlines), ('w', words), ('c', bytes)]
            .iter()
            .filter(|(flag, _)| flags.is_empty() || flags.contains(*flag))
            .map(|(_, value)| value.to_string())
            .chain((!name.is_empty()).then(|| name.to_string()))
            .collect();
        writeln!(out, "{}", fields.join(" "))
    })
}

fn rm(shell: &Shell, args: &[String]) -> Outcome {
    let (flags, paths) = options(args, "rRf")?;
    let recursive = flags.contains(['r', 'R']);
    let force = flags.contains('f');
    for operand in required(paths)? {
        let path = shell.resolve(operand);
        // A link is removed itself, never what it points to.
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if force && error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(at(&path, error).into()),
        };
        if metadata.is_dir() {
            if !recursive {
                return Err(format!("{operand}: is a directory (use -r)").into());
            }
            // Refuse the directory the shell is in, or one above it.
            let target = fs::canonicalize(&path)?;
            if fs::canonicalize(&shell.cwd)?.starts_with(&target) {
                return Err(format!("{operand}: contains the current directory").into());
            }
            fs::remove_dir_all(&path).map_err(|e| at(&path, e))?;
        } else {
            // A link to a directory is removed as a directory on Windows.
            fs::remove_file(&path)
                .or_else(|e| fs::remove_dir(&path).map_err(|_| e))
                .map_err(|e| at(&path, e))?;
        }
    }
    Ok(0)
}

fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    if from.is_dir() {
        fs::create_dir_all(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        }
    } else {
        fs::copy(from, to)?;
    }
    Ok(())
}

/// Refuse a copy or move that would destroy its source or never end.
fn check_target(from: &Path, to: &Path, operand: &str) -> Result<(), String> {
    let source = fs::canonicalize(from).map_err(|e| at(from, e))?;
    if fs::canonicalize(to).is_ok_and(|existing| existing == source) {
        return Err(format!("{operand}: source and destination are the same"));
    }
    let inside = to
        .parent()
        .and_then(|parent| fs::canonicalize(parent).ok())
        .is_some_and(|parent| parent.starts_with(&source));
    if source.is_dir() && inside {
        return Err(format!("{operand}: cannot put a directory into itself"));
    }
    Ok(())
}

/// Move across volumes: copy, then remove what was copied.
fn move_by_copy(from: &Path, to: &Path) -> io::Result<()> {
    if fs::symlink_metadata(from)?.is_symlink() {
        return Err(io::Error::other("cannot move a link to another volume"));
    }
    copy_tree(from, to)?;
    if from.is_dir() {
        fs::remove_dir_all(from)
    } else {
        fs::remove_file(from)
    }
}

fn copy_or_move(shell: &Shell, args: &[String], moving: bool) -> Outcome {
    let (flags, mut paths) = options(args, if moving { "f" } else { "rRf" })?;
    if paths.len() < 2 {
        return Err("needs a source and a destination".into());
    }
    let destination = shell.resolve(paths.pop().unwrap_or_default());
    if paths.len() > 1 && !destination.is_dir() {
        return Err("the destination of several sources must be a directory".into());
    }
    for operand in paths {
        let from = shell.resolve(operand);
        let to = match (destination.is_dir(), from.file_name()) {
            (true, Some(name)) => destination.join(name),
            _ => destination.clone(),
        };
        check_target(&from, &to, operand)?;
        if moving {
            match fs::rename(&from, &to) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {
                    move_by_copy(&from, &to).map_err(|e| at(&from, e))?;
                }
                Err(error) => return Err(at(&from, error).into()),
            }
        } else {
            if from.is_dir() && !flags.contains(['r', 'R']) {
                return Err(format!("{operand}: is a directory (use -r)").into());
            }
            copy_tree(&from, &to).map_err(|e| at(&from, e))?;
        }
    }
    Ok(0)
}

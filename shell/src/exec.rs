//! Runs a [`Script`]. Every stage of a pipeline writes to an operating system
//! pipe or a file, so commands that run in this process and external programs
//! connect the same way.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{self, PipeReader, PipeWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use editor_task_queue::{spawn_thread, ThreadRole, ThreadSpec};

use crate::builtins::{self, Io};
use crate::parse::{Command, Part, Pipeline, Redirect, Script, When, Word};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    Stdout,
    Stderr,
}

/// Receives what a script prints, from the shell's reader threads.
pub trait Output: Send + Sync {
    fn write(&self, stream: Stream, bytes: &[u8]);
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The handle the UI keeps on a running script: type into it or stop it.
#[derive(Default)]
pub struct Job {
    cancelled: AtomicBool,
    children: Mutex<Vec<u32>>,
    input: Mutex<Option<PipeWriter>>,
}

impl Job {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    /// Send one typed line to the command that is reading input.
    pub fn send_line(&self, line: &str) -> io::Result<()> {
        match lock(&self.input).as_mut() {
            Some(pipe) => writeln!(pipe, "{line}"),
            None => Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "no command is reading input",
            )),
        }
    }

    /// End of input (Ctrl+D).
    pub fn close_input(&self) {
        lock(&self.input).take();
    }

    /// Stop the script: kill the programs it started, and their children.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
        self.close_input();
        for pid in lock(&self.children).iter() {
            kill_tree(*pid);
        }
    }
}

fn kill_tree(pid: u32) {
    let mut command = if cfg!(windows) {
        let mut command = std::process::Command::new("taskkill");
        command.args(["/T", "/F", "/PID", &pid.to_string()]);
        command
    } else {
        let mut command = std::process::Command::new("kill");
        command.args(["-KILL", &pid.to_string()]);
        command
    };
    hide_console(&mut command);
    // Nothing to do if the program already ended.
    let _ = command.stdout(Stdio::null()).stderr(Stdio::null()).status();
}

/// A console program started by a GUI process would open a console window.
fn hide_console(command: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = command;
}

/// What a command reads from.
pub(crate) enum Source {
    Pipe(PipeReader),
    File(File),
}

impl Read for Source {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Pipe(pipe) => pipe.read(buffer),
            Self::File(file) => file.read(buffer),
        }
    }
}

impl From<Source> for Stdio {
    fn from(source: Source) -> Self {
        match source {
            Source::Pipe(pipe) => pipe.into(),
            Source::File(file) => file.into(),
        }
    }
}

/// What a command writes to.
pub(crate) enum Sink {
    Pipe(PipeWriter),
    File(File),
}

impl Sink {
    fn try_clone(&self) -> io::Result<Self> {
        Ok(match self {
            Self::Pipe(pipe) => Self::Pipe(pipe.try_clone()?),
            Self::File(file) => Self::File(file.try_clone()?),
        })
    }
}

impl Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Self::Pipe(pipe) => pipe.write(bytes),
            Self::File(file) => file.write(bytes),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Pipe(pipe) => pipe.flush(),
            Self::File(file) => file.flush(),
        }
    }
}

impl From<Sink> for Stdio {
    fn from(sink: Sink) -> Self {
        match sink {
            Sink::Pipe(pipe) => pipe.into(),
            Sink::File(file) => file.into(),
        }
    }
}

/// A stage of a pipeline that was started.
enum Stage {
    Done(i32),
    Thread(std::thread::JoinHandle<i32>),
    Child(std::process::Child),
}

struct Endpoints {
    stdin: Option<Source>,
    stdout: Sink,
    stderr: Sink,
    color: bool,
    /// Whether what goes to stderr is read by a person.
    err_color: bool,
    alone: bool,
}

#[derive(Debug, Clone)]
pub struct Shell {
    pub cwd: PathBuf,
    /// The environment given to programs.
    pub env: BTreeMap<String, String>,
    /// Shell variables that programs do not see (`x=1` without `export`).
    pub vars: BTreeMap<String, String>,
    pub last_status: i32,
    pub history: Vec<String>,
    /// Set by `exit`.
    pub exited: bool,
    /// Characters per line, for column listings and programs.
    pub columns: usize,
    /// Send errors down the same pipe as output, so a terminal shows both in
    /// the order they were written.
    pub merge_streams: bool,
    /// Where `pulsar <command>` finds the engine's commands. Without one the
    /// word is still never a program: it says no commands are available.
    pub internal: Option<crate::internal::HostRef>,
    /// Colours the structured output of engine commands (JSON) for a reader;
    /// without one the output is plain text.
    pub highlighter: Option<crate::format::HighlighterRef>,
    /// What `pushd` saved; the last is the next `popd`.
    pub(crate) stack: Vec<PathBuf>,
    /// The directory last used on each Windows drive.
    pub(crate) drives: BTreeMap<char, PathBuf>,
    previous_cwd: Option<PathBuf>,
}

impl Shell {
    pub fn new(cwd: PathBuf) -> Self {
        Self {
            cwd,
            env: std::env::vars_os()
                .map(|(key, value)| {
                    (
                        key.to_string_lossy().into_owned(),
                        value.to_string_lossy().into_owned(),
                    )
                })
                .collect(),
            vars: BTreeMap::new(),
            last_status: 0,
            history: Vec::new(),
            exited: false,
            columns: 80,
            merge_streams: false,
            internal: None,
            highlighter: None,
            stack: Vec::new(),
            drives: BTreeMap::new(),
            previous_cwd: None,
        }
    }

    pub(crate) fn previous_cwd(&self) -> Option<&Path> {
        self.previous_cwd.as_deref()
    }

    pub(crate) fn change_directory(&mut self, to: PathBuf) {
        self.previous_cwd = Some(std::mem::replace(&mut self.cwd, to));
    }

    pub fn var(&self, name: &str) -> Option<String> {
        if name == "?" {
            return Some(self.last_status.to_string());
        }
        if name == "PWD" {
            return Some(self.cwd.display().to_string());
        }
        if name == "OLDPWD" {
            return self.previous_cwd().map(|path| path.display().to_string());
        }
        if let Some(value) = self.vars.get(name) {
            return Some(value.clone());
        }
        self.env_var(name).map(str::to_owned)
    }

    /// Windows environment names ignore case.
    pub(crate) fn env_var(&self, name: &str) -> Option<&str> {
        if let Some(value) = self.env.get(name) {
            return Some(value);
        }
        if cfg!(windows) {
            return self
                .env
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.as_str());
        }
        None
    }

    pub fn home(&self) -> Option<PathBuf> {
        self.env_var("HOME")
            .or_else(|| self.env_var("USERPROFILE"))
            .map(PathBuf::from)
    }

    pub fn resolve(&self, path: &str) -> PathBuf {
        self.cwd.join(path)
    }

    /// One word to arguments: variables, `~`, then wildcards. A variable is
    /// never split on spaces, so paths with spaces stay whole.
    pub fn expand(&self, word: &Word) -> Vec<String> {
        let mut text = String::new();
        let mut pattern = String::new();
        let mut wildcard = false;
        let mut only_unquoted_vars = true;
        for (index, part) in word.0.iter().enumerate() {
            let (value, quoted) = match part {
                Part::Text { text, quoted } => {
                    only_unquoted_vars = false;
                    let mut value = text.clone();
                    let tilde = index == 0
                        && !*quoted
                        && (value == "~" || value.starts_with("~/") || value.starts_with("~\\"));
                    if let (true, Some(home)) = (tilde, self.home()) {
                        value.replace_range(..1, &home.display().to_string());
                    }
                    (value, *quoted)
                }
                Part::Var { name, quoted } => {
                    only_unquoted_vars &= !*quoted;
                    // A value is never read as a wildcard.
                    (self.var(name).unwrap_or_default(), true)
                }
            };
            for c in value.chars() {
                if !quoted && matches!(c, '*' | '?') {
                    wildcard = true;
                } else {
                    // `\0` marks the next character as literal.
                    pattern.push('\0');
                }
                pattern.push(c);
            }
            text.push_str(&value);
        }
        if text.is_empty() && only_unquoted_vars {
            return Vec::new();
        }
        if wildcard {
            let matches = crate::complete::glob(&self.cwd, &pattern);
            if !matches.is_empty() {
                return matches;
            }
        }
        vec![text]
    }

    fn expand_one(&self, word: &Word) -> String {
        self.expand(word).join(" ")
    }

    /// Run `script` to its end on the calling thread (call it off the UI
    /// thread). Returns the last status.
    pub fn run(&mut self, script: &Script, job: &Arc<Job>, output: &Arc<dyn Output>) -> i32 {
        for pipeline in &script.0 {
            if job.cancelled() || self.exited {
                break;
            }
            let runs = match pipeline.when {
                When::Always => true,
                When::IfSucceeded => self.last_status == 0,
                When::IfFailed => self.last_status != 0,
            };
            if runs {
                self.last_status = match self.run_pipeline(pipeline, job, output) {
                    Ok(status) => status,
                    Err(error) => {
                        output.write(Stream::Stderr, format!("{error}\n").as_bytes());
                        1
                    }
                };
            }
        }
        if job.cancelled() {
            self.last_status = 130;
        }
        self.last_status
    }

    fn run_pipeline(
        &mut self,
        pipeline: &Pipeline,
        job: &Arc<Job>,
        output: &Arc<dyn Output>,
    ) -> io::Result<i32> {
        let (out_writer, out_forward) = forward(Stream::Stdout, output.clone())?;
        let (err_writer, err_forward) = if self.merge_streams {
            (out_writer.try_clone()?, None)
        } else {
            let (writer, thread) = forward(Stream::Stderr, output.clone())?;
            (writer, Some(thread))
        };

        // The first command reads what is typed while it runs.
        let (typed, typing) = io::pipe()?;
        *lock(&job.input) = Some(typing);
        let mut stdin = Some(Source::Pipe(typed));

        let count = pipeline.commands.len();
        let mut stages = Vec::with_capacity(count);
        let mut failure = None;
        for (index, command) in pipeline.commands.iter().enumerate() {
            let last = index + 1 == count;
            let (stdout, next) = if last {
                (Sink::Pipe(out_writer.try_clone()?), None)
            } else {
                let (reader, writer) = io::pipe()?;
                (Sink::Pipe(writer), Some(Source::Pipe(reader)))
            };
            let endpoints = Endpoints {
                stdin: stdin.take(),
                stdout,
                stderr: Sink::Pipe(err_writer.try_clone()?),
                // Colour only what the user reads.
                color: last,
                err_color: true,
                alone: count == 1,
            };
            stdin = next;
            match self.start(command, endpoints, job) {
                Ok(stage) => stages.push(stage),
                Err(error) => {
                    failure = Some(error);
                    break;
                }
            }
        }
        // The readers end when every writer is gone.
        drop((stdin, out_writer, err_writer));

        let mut status = 0;
        for stage in stages {
            status = match stage {
                Stage::Done(status) => status,
                Stage::Thread(thread) => thread.join().unwrap_or(101),
                Stage::Child(mut child) => {
                    let status = child.wait()?.code().unwrap_or(130);
                    lock(&job.children).retain(|pid| *pid != child.id());
                    status
                }
            };
        }
        job.close_input();
        for thread in std::iter::once(out_forward).chain(err_forward) {
            // A reader that panicked has nothing left to report.
            let _ = thread.join();
        }
        match failure {
            Some(error) => Err(error),
            None => Ok(status),
        }
    }

    fn start(
        &mut self,
        command: &Command,
        mut endpoints: Endpoints,
        job: &Arc<Job>,
    ) -> io::Result<Stage> {
        for redirect in &command.redirects {
            match redirect {
                Redirect::Input(from) => {
                    let path = self.resolve(&self.expand_one(from));
                    let file = File::open(&path).map_err(|e| in_file(&path, e))?;
                    endpoints.stdin = Some(Source::File(file));
                }
                Redirect::Stdout { to, append } => {
                    endpoints.stdout = Sink::File(self.open_target(to, *append)?);
                    endpoints.color = false;
                }
                Redirect::Stderr { to, append } => {
                    endpoints.stderr = Sink::File(self.open_target(to, *append)?);
                    endpoints.err_color = false;
                }
                Redirect::StderrToStdout => {
                    endpoints.stderr = endpoints.stdout.try_clone()?;
                    endpoints.err_color = endpoints.color;
                }
            }
        }

        let args: Vec<String> = command
            .words
            .iter()
            .flat_map(|word| self.expand(word))
            .collect();
        let assigns: Vec<(String, String)> = command
            .assigns
            .iter()
            .map(|(name, value)| (name.clone(), self.expand_one(value)))
            .collect();

        if args.is_empty() {
            self.vars.extend(assigns);
            return Ok(Stage::Done(0));
        }
        // `pulsar ...` is an engine command, never a program (not even one
        // called pulsar on the PATH).
        if crate::internal::is_internal(command) {
            return self.start_internal(args, endpoints, job);
        }
        let args = habits(args);

        // `command ls` runs the program called `ls`, not ours.
        let external_only = args[0] == "command" && args.len() > 1;
        let args = &args[usize::from(external_only)..];
        let name = &args[0];

        if !external_only && builtins::is_builtin(name) {
            return self.start_builtin(args, endpoints, job);
        }

        let Some(program) = self.find_program(name) else {
            writeln!(endpoints.stderr, "{name}: command not found")?;
            return Ok(Stage::Done(127));
        };
        let mut process = std::process::Command::new(program);
        process
            .args(&args[1..])
            .current_dir(&self.cwd)
            .env_clear()
            .envs(&self.env);
        if endpoints.color {
            // Output goes through a pipe; ask tools to colour it anyway.
            let columns = self.columns.to_string();
            let sized = [
                ("COLUMNS", columns.as_str()),
                // Cargo draws no progress bar into a pipe unless told its width.
                ("CARGO_TERM_PROGRESS_WIDTH", columns.as_str()),
            ];
            for (key, value) in COLOR_ENV.iter().chain(&sized) {
                if self.env_var(key).is_none() {
                    process.env(key, value);
                }
            }
        }
        process
            .envs(assigns)
            .stdin(endpoints.stdin.map_or_else(Stdio::null, Stdio::from))
            .stdout(endpoints.stdout)
            .stderr(endpoints.stderr);
        hide_console(&mut process);
        let child = process
            .spawn()
            .map_err(|e| io::Error::new(e.kind(), format!("{name}: {e}")))?;
        lock(&job.children).push(child.id());
        if job.cancelled() {
            kill_tree(child.id());
        }
        Ok(Stage::Child(child))
    }

    fn start_builtin(
        &mut self,
        args: &[String],
        endpoints: Endpoints,
        job: &Arc<Job>,
    ) -> io::Result<Stage> {
        let mut io = Io {
            stdin: endpoints.stdin,
            stdout: endpoints.stdout,
            stderr: endpoints.stderr,
            color: endpoints.color,
            job: job.clone(),
        };
        // Alone it may change this shell. In a pipeline it gets a copy, on its
        // own thread so the stages run at the same time.
        if endpoints.alone {
            if !builtins::reads_input(args) {
                io.stdin = None;
                job.close_input();
            }
            return Ok(Stage::Done(builtins::run(self, args, &mut io)));
        }
        let mut copy = self.clone();
        let args = args.to_vec();
        let spec =
            ThreadSpec::new(format!("shell-{}", args[0]), ThreadRole::Io).owner("pulsar.terminal");
        Ok(Stage::Thread(spawn_thread(spec, move || {
            builtins::run(&mut copy, &args, &mut io)
        })?))
    }

    /// `pulsar <words>`: the engine's command, run like a built-in (here when
    /// alone, on its own thread in a pipeline).
    fn start_internal(
        &mut self,
        args: Vec<String>,
        endpoints: Endpoints,
        job: &Arc<Job>,
    ) -> io::Result<Stage> {
        let mut io = Io {
            stdin: endpoints.stdin,
            stdout: endpoints.stdout,
            stderr: endpoints.stderr,
            color: endpoints.color,
            job: job.clone(),
        };
        let host = self.internal.clone();
        let highlighter = self.highlighter.clone();
        let columns = self.columns;
        let err_color = endpoints.err_color;
        let run = move |io: &mut Io| {
            // Colour only for a reader: the last stage, not redirected.
            let render = crate::format::Render {
                color: io.color,
                color_err: err_color,
                columns,
                wide: false,
                highlighter: highlighter.as_ref().map(|h| &*h.0),
            };
            let outcome =
                crate::internal::execute_with(host.as_ref().map(|h| &*h.0), &args[1..], &render);
            // The next stage may have stopped reading.
            let _ = io.stdout.write_all(outcome.stdout.as_bytes());
            let _ = io.stderr.write_all(outcome.stderr.as_bytes());
            outcome.status
        };
        if endpoints.alone {
            // It reads no input: nothing waits for what is typed.
            io.stdin = None;
            job.close_input();
            return Ok(Stage::Done(run(&mut io)));
        }
        let spec = ThreadSpec::new("shell-pulsar", ThreadRole::Io).owner("pulsar.terminal");
        Ok(Stage::Thread(spawn_thread(spec, move || run(&mut io))?))
    }

    fn open_target(&self, to: &Word, append: bool) -> io::Result<File> {
        let path = self.resolve(&self.expand_one(to));
        OpenOptions::new()
            .create(true)
            .write(true)
            .append(append)
            .truncate(!append)
            .open(&path)
            .map_err(|e| in_file(&path, e))
    }

    pub fn find_program(&self, name: &str) -> Option<PathBuf> {
        which::which_in(name, self.env_var("PATH"), &self.cwd).ok()
    }
}

const COLOR_ENV: &[(&str, &str)] = &[
    ("FORCE_COLOR", "1"),
    ("CLICOLOR_FORCE", "1"),
    ("CARGO_TERM_COLOR", "always"),
    ("CARGO_TERM_PROGRESS_WHEN", "always"),
    ("TERM", "xterm-256color"),
];

/// Spellings people type from habit, as the commands they mean.
fn habits(mut args: Vec<String>) -> Vec<String> {
    let replacement: &[&str] = match args[0].as_str() {
        "cd.." => &["cd", ".."],
        ".." => &["cd", ".."],
        "..." => &["cd", "../.."],
        "cd..." => &["cd", "../.."],
        "cd\\" => &["cd", "\\"],
        "cd/" => &["cd", "/"],
        "cd~" => &["cd", "~"],
        "cd-" => &["cd", "-"],
        "ll" => &["ls", "-alF"],
        "la" => &["ls", "-A"],
        "dir" => &["ls"],
        // `D:` alone changes drive.
        drive if args.len() == 1 && crate::navigate::drive_letter(drive).is_some() => {
            args.insert(0, "cd".into());
            return args;
        }
        _ => return args,
    };
    args.splice(..1, replacement.iter().map(|word| word.to_string()));
    args
}

fn in_file(path: &Path, error: io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{}: {error}", path.display()))
}

/// A pipe whose far end is copied to `output` as it arrives.
fn forward(
    stream: Stream,
    output: Arc<dyn Output>,
) -> io::Result<(PipeWriter, std::thread::JoinHandle<()>)> {
    let (mut reader, writer) = io::pipe()?;
    let spec = ThreadSpec::new("shell-output", ThreadRole::Io).owner("pulsar.terminal");
    let thread = spawn_thread(spec, move || {
        let mut buffer = vec![0; 64 * 1024];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => output.write(stream, &buffer[..read]),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
    })?;
    Ok((writer, thread))
}

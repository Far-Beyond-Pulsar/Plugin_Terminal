//! The terminal window: each command and its output is a block, typed in a
//! text field at the bottom. The block list is virtualized, so only the rows on
//! screen are laid out and drawn, however long the output is. Commands run in
//! the plugin's own shell (`pulsar_shell`); a full-screen program takes the
//! window over on the character grid until it ends.

use rust_i18n::t;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use alacritty_terminal::vte::ansi::{Color as GridColor, Rgb};
use futures::channel::oneshot;
use gpui::prelude::FluentBuilder as _;
use gpui::*;
use plugin_editor_api::tracing;
use pulsar_shell::ansi::{AnsiBuffer, Color, Line, Style, Wrap};
use pulsar_shell::complete::{complete, Completion};
use pulsar_shell::parse::full_screen_words;
use pulsar_shell::{parse, Job, Output, Script, Shell, Stream};
use ui::button::{Button, ButtonVariants as _};
use ui::input::{InputEvent, InputState, TextInput};
use ui::scroll::{Scrollbar, ScrollbarState};
use ui::{h_flex, v_flex, ActiveTheme as _, Disableable as _, IconName, Sizable as _};

use crate::settings::{self, TerminalSettings};
use crate::terminal_core::{Event as GridEvent, Program, Terminal};

actions!(block_terminal, [EndInput, ClearBlocks]);

const CONTEXT: &str = "BlockTerminal";
/// Fixed-width fonts, the first installed one wins: columns only line up in
/// one.
const FONTS: &[&str] = &[
    "JetBrains Mono",
    "Cascadia Mono",
    "Consolas",
    "Menlo",
    "DejaVu Sans Mono",
];
/// The status stripe down a row's left edge, in pixels.
const STRIPE: f32 = 2.0;
/// A row's padding on each side, in rems. The scrollbar lies over the right.
const ROW_PADDING: f32 = 0.75;
/// Characters shaped to measure one: enough that rounding does not add up.
const SAMPLE: usize = 200;
/// This close to the end, in pixels, is at the end. It covers rounding only:
/// anything more would pull the user's own scrolling back.
const AT_END: f32 = 1.0;
/// How often new output is drawn.
const FRAME: Duration = Duration::from_millis(16);
const MAX_SUGGESTIONS: usize = 12;

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-d", EndInput, Some(CONTEXT)),
        KeyBinding::new("ctrl-l", ClearBlocks, Some(CONTEXT)),
    ]);
}

/// What a running command has printed so far, shared with the shell's reader
/// threads.
struct Printed {
    buffer: Mutex<AnsiBuffer>,
    changed: AtomicBool,
}

impl Printed {
    fn new(lines: usize) -> Arc<Self> {
        Arc::new(Self {
            buffer: Mutex::new(AnsiBuffer::new(lines)),
            changed: AtomicBool::new(false),
        })
    }

    fn lock(&self) -> MutexGuard<'_, AnsiBuffer> {
        self.buffer.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Output for Printed {
    fn write(&self, _stream: Stream, bytes: &[u8]) {
        self.lock().write(bytes);
        self.changed.store(true, Ordering::Release);
    }
}

struct Block {
    id: u64,
    command: SharedString,
    directory: SharedString,
    printed: Arc<Printed>,
    started: Instant,
    /// The output as wrapped to the window.
    wrap: Wrap,
    /// The exit status and how long it ran; `None` while running.
    finished: Option<(i32, Duration)>,
}

#[derive(Clone, Copy)]
enum Row {
    Header(usize),
    Output(usize, usize),
    Gap,
}

/// A header, the output lines and a gap for each block.
fn row_at(starts: &[usize], total: usize, row: usize) -> Row {
    let block = starts.partition_point(|start| *start <= row) - 1;
    let end = starts.get(block + 1).copied().unwrap_or(total);
    match row - starts[block] {
        0 => Row::Header(block),
        _ if row + 1 == end => Row::Gap,
        offset => Row::Output(block, offset - 1),
    }
}

struct Running {
    job: Arc<Job>,
    /// The shell comes back when the script ends.
    done: oneshot::Receiver<Shell>,
}

/// What a tab tells the window that holds it.
pub enum BlockTerminalEvent {
    /// `exit` was run.
    Closed,
}

impl EventEmitter<BlockTerminalEvent> for BlockTerminal {}

pub struct BlockTerminal {
    /// A copy while a command runs, for completion; replaced when it ends.
    shell: Shell,
    prompt: Entity<InputState>,
    blocks: Vec<Block>,
    next_block: u64,
    running: Option<Running>,
    grid: Option<(Entity<Terminal>, Subscription)>,
    rows: UniformListScrollHandle,
    scrollbar: ScrollbarState,
    /// Go to the end with the next rows: a command was just run.
    jump_to_end: bool,
    /// The rows in the list when it was last built.
    listed_rows: usize,
    /// The fixed-width font in use.
    font: SharedString,
    /// The first installed of [`FONTS`]: the font while the settings name none.
    installed_font: SharedString,
    /// The person's settings, read again as the window draws.
    settings: TerminalSettings,
    completion: Option<Completion>,
    /// The history entry shown, and what was typed before browsing.
    browsing: Option<(usize, String)>,
    branch: Option<SharedString>,
    _prompt_events: Subscription,
}

impl BlockTerminal {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let directory = engine_state::get_project_path()
            .map(PathBuf::from)
            .filter(|path| is_local_dir(path))
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        let mut shell = Shell::new(directory);
        // `pulsar <command>` runs an engine command, never a program.
        shell.internal = Some(crate::engine_commands::host());
        // One pipe, so output and errors appear in the order written.
        shell.merge_streams = true;
        let prompt = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t!("Terminal.Prompt.Command").to_string())
        });
        let prompt_events = cx.subscribe_in(&prompt, window, Self::on_prompt_event);
        Self {
            branch: git_branch(&shell.cwd),
            shell,
            prompt,
            blocks: Vec::new(),
            next_block: 0,
            running: None,
            grid: None,
            rows: UniformListScrollHandle::new(),
            scrollbar: ScrollbarState::default(),
            jump_to_end: false,
            listed_rows: 0,
            font: monospace_font(cx),
            installed_font: monospace_font(cx),
            settings: settings::current(),
            completion: None,
            browsing: None,
            _prompt_events: prompt_events,
        }
    }

    fn on_prompt_event(
        &mut self,
        _: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::PressEnter { .. } => self.submit(window, cx),
            InputEvent::Change => {
                self.completion = None;
                cx.notify();
            }
            _ => {}
        }
    }

    fn typed(&self, cx: &App) -> String {
        self.prompt.read(cx).value().to_string()
    }

    fn set_prompt(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt
            .update(cx, |prompt, cx| prompt.set_value(text, window, cx));
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let line = self.typed(cx);
        self.completion = None;
        self.browsing = None;
        if let Some(running) = &self.running {
            if let Err(error) = running.job.send_line(&line) {
                tracing::warn!("The terminal could not send input: {error}");
                return;
            }
            // Programs reading a pipe do not echo; show what was sent.
            if let Some(block) = self.blocks.last() {
                block
                    .printed
                    .write(Stream::Stdout, format!("{line}\n").as_bytes());
            }
            self.set_prompt(String::new(), window, cx);
            cx.notify();
            return;
        }
        if line.trim().is_empty() {
            return;
        }
        self.set_prompt(String::new(), window, cx);
        self.run(line, window, cx);
    }

    fn push_block(&mut self, command: &str) -> Arc<Printed> {
        let settings = &self.settings;
        let excess = (self.blocks.len() + 1).saturating_sub(settings.kept_commands);
        self.blocks.drain(..excess);
        let printed = Printed::new(settings.output_lines);
        self.blocks.push(Block {
            id: self.next_block,
            command: command.to_string().into(),
            directory: short_path(&self.shell).into(),
            printed: printed.clone(),
            started: Instant::now(),
            wrap: Wrap::default(),
            finished: None,
        });
        self.next_block += 1;
        printed
    }

    fn finish_block(&mut self, status: i32) {
        if let Some(block) = self.blocks.last_mut() {
            block.finished = Some((status, block.started.elapsed()));
        }
    }

    fn run(&mut self, line: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.running.is_some() || self.grid.is_some() {
            return;
        }
        self.shell.history.push(line.clone());
        let printed = self.push_block(&line);
        self.shell.columns = visible_columns(&self.font, self.settings.font_size, window);
        self.jump_to_end = true;
        match parse(&line) {
            Err(error) => {
                printed.write(Stream::Stderr, format!("{error}\n").as_bytes());
                self.finish_block(2);
                self.shell.last_status = 2;
            }
            Ok(script) => match full_screen_words(&script) {
                Some(words) => {
                    let args: Vec<String> = words
                        .iter()
                        .flat_map(|word| self.shell.expand(word))
                        .collect();
                    self.open_grid(args, window, cx);
                }
                None => self.start(script, printed, window, cx),
            },
        }
        cx.notify();
    }

    fn start(
        &mut self,
        script: Script,
        printed: Arc<Printed>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let job = Job::new();
        let (sender, done) = oneshot::channel();
        // Engine command output is coloured with the editor's syntax theme and the
        // app's palette as they are now (a pipe or a redirect still gets plain text).
        self.shell.highlighter = Some(crate::engine_highlight::highlighter(
            cx.theme().highlight_theme.clone(),
            cx,
        ));
        let mut shell = self.shell.clone();
        let worker_job = job.clone();
        let output: Arc<dyn Output> = printed.clone();
        let spec = editor_task_queue::ThreadSpec::new(
            "terminal-command",
            editor_task_queue::ThreadRole::Io,
        )
        .owner("pulsar.terminal");
        let spawned = editor_task_queue::spawn_thread(spec, move || {
            shell.run(&script, &worker_job, &output);
            // The window may have closed.
            let _ = sender.send(shell);
        });
        if let Err(error) = spawned {
            printed.write(Stream::Stderr, format!("{error}\n").as_bytes());
            self.finish_block(1);
            return;
        }
        self.running = Some(Running { job, done });
        self.prompt.update(cx, |prompt, cx| {
            prompt.set_placeholder(t!("Terminal.Prompt.RunningInput").to_string(), window, cx)
        });
        cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(FRAME).await;
            let more = this.update_in(cx, |this, window, cx| this.tick(window, cx));
            if !matches!(more, Ok(true)) {
                break;
            }
        })
        .detach();
    }

    /// Draw new output and notice the end; false once the command is over.
    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(running) = &mut self.running else {
            return false;
        };
        let finished = match running.done.try_recv() {
            Ok(None) => None,
            Ok(Some(shell)) => Some(Some(shell)),
            // The worker panicked; keep the shell as it was.
            Err(oneshot::Canceled) => Some(None),
        };
        let Some(block) = self.blocks.last() else {
            return false;
        };
        let changed = block.printed.changed.swap(false, Ordering::AcqRel);
        let cleared = std::mem::take(&mut block.printed.lock().cleared);
        if cleared {
            let current = self.blocks.len() - 1;
            self.blocks.drain(..current);
        }
        if changed {
            cx.notify();
        }
        let Some(shell) = finished else {
            return true;
        };
        self.running = None;
        let status = match shell {
            Some(shell) => {
                self.shell = shell;
                self.shell.last_status
            }
            None => 101,
        };
        self.finish_block(status);
        if cleared
            && self
                .blocks
                .last()
                .is_some_and(|b| b.printed.lock().is_empty())
        {
            self.blocks.clear();
        }
        self.branch = git_branch(&self.shell.cwd);
        self.prompt.update(cx, |prompt, cx| {
            prompt.set_placeholder(t!("Terminal.Prompt.Command").to_string(), window, cx)
        });
        if self.shell.exited {
            cx.emit(BlockTerminalEvent::Closed);
        }
        cx.notify();
        false
    }

    /// Whether the end of the list, as last drawn, is in view.
    fn at_end(&self) -> bool {
        let (offset, furthest) = self.scroll_position();
        // The offset is negative as the list scrolls down.
        furthest + offset <= px(AT_END)
    }

    /// New rows keep the end in view if it was in view before them. This asks
    /// only when rows arrive, so it never overrides the user's scrolling.
    fn follow_new_rows(&mut self, total: usize) {
        let arrived = total != std::mem::replace(&mut self.listed_rows, total);
        let jump = std::mem::take(&mut self.jump_to_end);
        if jump || (arrived && self.at_end()) {
            self.rows.scroll_to_bottom();
        }
    }

    fn open_grid(&mut self, args: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some((name, rest)) = args.split_first() else {
            self.finish_block(0);
            return;
        };
        let Some(path) = self.shell.find_program(name) else {
            self.fail_block(format!("{name}: command not found"), 127);
            return;
        };
        let program = Program {
            name: name.clone(),
            path: path.display().to_string(),
            args: rest.to_vec(),
            working_directory: self.shell.cwd.clone(),
            env: self.shell.env.clone().into_iter().collect(),
        };
        let (session, events) = match Terminal::start(program) {
            Ok(started) => started,
            Err(error) => {
                self.fail_block(format!("{error:#}"), 1);
                return;
            }
        };
        let terminal = cx.new(|cx| Terminal::new(session, events, cx));
        let exit = cx.subscribe_in(&terminal, window, |this, _, event, window, cx| {
            if matches!(event, GridEvent::Exited) {
                this.close_grid(window, cx);
            }
        });
        let focus = terminal.focus_handle(cx);
        window.focus(&focus, cx);
        self.grid = Some((terminal, exit));
    }

    fn fail_block(&mut self, message: String, status: i32) {
        if let Some(block) = self.blocks.last() {
            block
                .printed
                .write(Stream::Stderr, format!("{message}\n").as_bytes());
        }
        self.finish_block(status);
        self.shell.last_status = status;
    }

    fn close_grid(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((grid, _)) = self.grid.take() else {
            return;
        };
        // A hidden tab must not take focus from the one on screen.
        let focused = grid.focus_handle(cx).is_focused(window);
        if let Some(block) = self.blocks.last() {
            block
                .printed
                .write(Stream::Stdout, b"(ran on the character grid)\n");
        }
        self.finish_block(0);
        self.branch = git_branch(&self.shell.cwd);
        if focused {
            self.focus(window, cx);
        }
        cx.notify();
    }

    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    /// The list's scroll offset (zero at the top, negative below it) and how
    /// far it can scroll.
    pub fn scroll_position(&self) -> (Pixels, Pixels) {
        let state = self.rows.0.borrow();
        let handle = &state.base_handle;
        (handle.offset().y, handle.max_offset().height)
    }

    /// Where the output list was last drawn.
    pub fn list_bounds(&self) -> Bounds<Pixels> {
        self.rows.0.borrow().base_handle.bounds()
    }

    /// The tab's label: the running command, else the current directory.
    pub fn title(&self) -> SharedString {
        if self.running.is_some() || self.grid.is_some() {
            if let Some(block) = self.blocks.last() {
                return shorten(&block.command, 24).into();
            }
        }
        let cwd = &self.shell.cwd;
        let name = cwd.file_name().unwrap_or(cwd.as_os_str());
        shorten(&name.to_string_lossy(), 24).into()
    }

    /// Give the keyboard to what this tab shows.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.grid {
            Some((grid, _)) => {
                let focus = grid.focus_handle(cx);
                window.focus(&focus, cx);
            }
            None => self
                .prompt
                .update(cx, |prompt, cx| prompt.focus(window, cx)),
        }
    }

    /// Stop the running command. Killing a process tree takes a moment, so it
    /// happens off the UI thread.
    fn stop(&mut self) {
        if let Some(running) = &self.running {
            cancel_in_background(running.job.clone());
        }
    }

    fn previous(&mut self, _: &ui::input::MoveUp, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let (index, draft) = match &self.browsing {
            Some((index, draft)) => (*index, draft.clone()),
            None => (self.shell.history.len(), self.typed(cx)),
        };
        // The nearest earlier command that starts with what was typed.
        let found = self.shell.history[..index]
            .iter()
            .rposition(|line| line.starts_with(&draft));
        if let Some(found) = found {
            let line = self.shell.history[found].clone();
            self.set_prompt(line, window, cx);
            self.browsing = Some((found, draft));
        }
    }

    fn next(&mut self, _: &ui::input::MoveDown, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let Some((index, draft)) = self.browsing.take() else {
            return;
        };
        let found = self.shell.history[index + 1..]
            .iter()
            .position(|line| line.starts_with(&draft));
        match found {
            Some(offset) => {
                let found = index + 1 + offset;
                let line = self.shell.history[found].clone();
                self.set_prompt(line, window, cx);
                self.browsing = Some((found, draft));
            }
            None => self.set_prompt(draft, window, cx),
        }
    }

    fn tab(&mut self, _: &ui::input::IndentInline, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let typed = self.typed(cx);
        let completion = complete(&self.shell, &typed);
        let shared = completion.common_prefix();
        if completion.candidates.len() == 1 {
            self.accept(
                completion.start,
                completion.candidates[0].clone(),
                window,
                cx,
            );
        } else if shared.len() > typed.len() - completion.start {
            let line = format!("{}{shared}", &typed[..completion.start]);
            self.set_prompt(line, window, cx);
        } else if !completion.candidates.is_empty() {
            self.completion = Some(completion);
        }
        cx.notify();
    }

    fn accept(
        &mut self,
        start: usize,
        candidate: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let typed = self.typed(cx);
        let space = if candidate.ends_with(['/', '"']) {
            ""
        } else {
            " "
        };
        let head = typed.get(..start).unwrap_or(&typed);
        let line = format!("{head}{candidate}{space}");
        self.completion = None;
        self.set_prompt(line, window, cx);
        self.prompt
            .update(cx, |prompt, cx| prompt.focus(window, cx));
    }

    /// Ctrl+C with an empty prompt stops the command; otherwise it copies.
    fn interrupt(&mut self, _: &ui::input::Copy, _: &mut Window, cx: &mut Context<Self>) {
        if self.running.is_some() && self.typed(cx).is_empty() {
            cx.stop_propagation();
            self.stop();
        }
    }

    fn dismiss(&mut self, _: &ui::input::Escape, window: &mut Window, cx: &mut Context<Self>) {
        if self.completion.take().is_none() {
            self.set_prompt(String::new(), window, cx);
        }
        self.browsing = None;
        cx.stop_propagation();
        cx.notify();
    }

    fn end_input(&mut self, _: &EndInput, _: &mut Window, _: &mut Context<Self>) {
        if let Some(running) = &self.running {
            running.job.close_input();
        }
    }

    fn clear(&mut self, _: &ClearBlocks, _: &mut Window, cx: &mut Context<Self>) {
        // A running command keeps its block.
        let keep = usize::from(self.running.is_some());
        let drop = self.blocks.len().saturating_sub(keep);
        self.blocks.drain(..drop);
        cx.notify();
    }

    fn render_rows(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let (starts, total) = self.layout();
        range
            .map(|row| match row_at(&starts, total, row) {
                Row::Header(block) => self.render_header(block, cx),
                Row::Output(block, line) => self.render_line(block, line, cx),
                Row::Gap => div().h(px(self.settings.row_height())).into_any_element(),
            })
            .collect()
    }

    /// The first row of each block, and the number of rows.
    fn layout(&self) -> (Vec<usize>, usize) {
        let mut total = 0;
        let starts = self
            .blocks
            .iter()
            .map(|block| {
                let start = total;
                total += block.wrap.rows() + 2;
                start
            })
            .collect();
        (starts, total)
    }

    /// The blocks as a virtualized list: only the rows on screen are built,
    /// under a scrollbar, as in the SceneDB Inspector. Long lines wrap, so
    /// there is nothing to scroll sideways.
    fn render_list(&mut self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let columns = visible_columns(&self.font, self.settings.font_size, window);
        for block in &mut self.blocks {
            block.wrap.update(&block.printed.lock(), columns);
        }
        let (_, total) = self.layout();
        self.follow_new_rows(total);
        let list = uniform_list(
            "blocks",
            total,
            cx.processor(|this, range: Range<usize>, _, cx| this.render_rows(range, cx)),
        )
        .size_full()
        .track_scroll(&self.rows);
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .font_family(self.font.clone())
            .text_size(px(self.settings.font_size))
            .child(list)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(Scrollbar::uniform_scroll(&self.scrollbar, &self.rows)),
            )
    }

    fn status_color(block: &Block, cx: &App) -> Hsla {
        match block.finished {
            None => cx.theme().info,
            Some((0, _)) => cx.theme().success,
            Some(_) => cx.theme().danger,
        }
    }

    /// A row of a block, with the status stripe down its left edge.
    fn block_row(color: Hsla, height: f32) -> Div {
        h_flex()
            .h(px(height))
            .w_full()
            .px_3()
            .gap_2()
            .overflow_hidden()
            .whitespace_nowrap()
            .border_l_2()
            .border_color(color)
    }

    fn render_header(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let block = &self.blocks[index];
        let color = Self::status_color(block, cx);
        let status = match block.finished {
            None => "running".to_string(),
            Some((0, time)) => format_duration(time),
            Some((status, time)) => format!("exit {status} · {}", format_duration(time)),
        };
        let command = block.command.clone();
        let rerun = block.command.to_string();
        let printed = block.printed.clone();
        let id = block.id as usize;
        Self::block_row(color, self.settings.row_height())
            .bg(cx.theme().secondary)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(command),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(block.directory.clone()),
            )
            .child(div().flex_none().text_xs().text_color(color).child(status))
            .child(
                Button::new(("copy-output", id))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Copy)
                    .tooltip(t!("Terminal.CopyOutput").to_string())
                    .on_click(move |_, _, cx| {
                        let text = printed.lock().text();
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    }),
            )
            .child(
                Button::new(("run-again", id))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Redo)
                    .tooltip(t!("Terminal.RunAgain").to_string())
                    .disabled(self.running.is_some())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.run(rerun.clone(), window, cx);
                    })),
            )
            .into_any_element()
    }

    fn render_line(&self, block: usize, row: usize, cx: &App) -> AnyElement {
        let block = &self.blocks[block];
        let color = Self::status_color(block, cx);
        let buffer = block.printed.lock();
        let content = block.wrap.row(&buffer, row).map(|line| styled(&line, cx));
        Self::block_row(color, self.settings.row_height())
            .children(content)
            .into_any_element()
    }

    fn render_chips(&self, cx: &App) -> impl IntoElement {
        let chip = |text: SharedString, color: Hsla| {
            div()
                .px_2()
                .rounded(px(4.0))
                .bg(cx.theme().secondary)
                .text_xs()
                .text_color(color)
                .child(text)
        };
        let status = self.shell.last_status;
        h_flex()
            .gap_2()
            .child(chip(short_path(&self.shell).into(), cx.theme().info))
            .when_some(self.branch.clone(), |row, branch| {
                row.child(chip(branch, cx.theme().success))
            })
            .when(status != 0, |row| {
                row.child(chip(format!("exit {status}").into(), cx.theme().danger))
            })
    }

    fn render_suggestions(&self, cx: &mut Context<Self>) -> Option<Div> {
        let completion = self.completion.as_ref()?;
        let start = completion.start;
        let hidden = completion.candidates.len().saturating_sub(MAX_SUGGESTIONS);
        let buttons = completion
            .candidates
            .iter()
            .take(MAX_SUGGESTIONS)
            .enumerate()
            .map(|(index, candidate)| {
                let candidate = candidate.clone();
                Button::new(("suggestion", index))
                    .ghost()
                    .xsmall()
                    .label(candidate.clone())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.accept(start, candidate.clone(), window, cx);
                    }))
            })
            .collect::<Vec<_>>();
        Some(
            h_flex()
                .gap_1()
                .flex_wrap()
                .children(buttons)
                .when(hidden > 0, |row| {
                    row.child(
                        div()
                            .text_xs()
                            .child(t!("Terminal.MoreSuggestions", count = hidden).to_string()),
                    )
                }),
        )
    }

    fn render_prompt(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .debug_selector(|| "terminal-prompt".into())
            .w_full()
            .gap_2()
            .p_3()
            .border_t_1()
            .border_color(cx.theme().border)
            .children(self.render_suggestions(cx))
            .child(self.render_chips(cx))
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .capture_action(cx.listener(Self::previous))
                    .capture_action(cx.listener(Self::next))
                    .capture_action(cx.listener(Self::tab))
                    .capture_action(cx.listener(Self::interrupt))
                    .capture_action(cx.listener(Self::dismiss))
                    .child(
                        div()
                            .debug_selector(|| "terminal-input".into())
                            .flex_1()
                            .child(TextInput::new(&self.prompt)),
                    )
                    .when(self.running.is_some(), |row| {
                        row.child(
                            Button::new("stop")
                                .danger()
                                .small()
                                .label(t!("Terminal.Stop").to_string())
                                .on_click(cx.listener(|this, _, _, _| this.stop())),
                        )
                    }),
            )
    }
}

fn cancel_in_background(job: Arc<Job>) {
    let spec =
        editor_task_queue::ThreadSpec::new("terminal-stop", editor_task_queue::ThreadRole::Io)
            .owner("pulsar.terminal");
    if let Err(error) = editor_task_queue::spawn_thread(spec, move || job.cancel()) {
        tracing::error!("The terminal could not stop the command: {error}");
    }
}

impl Drop for BlockTerminal {
    fn drop(&mut self) {
        // Closing the window ends what it started.
        if let Some(running) = &self.running {
            cancel_in_background(running.job.clone());
        }
    }
}

impl Render for BlockTerminal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.settings = settings::current();
        self.font = match self.settings.font_family.as_str() {
            "" => self.installed_font.clone(),
            family => family.to_owned().into(),
        };
        let root = v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground);
        if let Some((grid, _)) = &self.grid {
            return root.child(grid.clone()).into_any_element();
        }
        root.key_context(CONTEXT)
            .on_action(cx.listener(Self::end_input))
            .on_action(cx.listener(Self::clear))
            .child(self.render_list(window, cx))
            .child(self.render_prompt(cx))
            .into_any_element()
    }
}

fn grid_color(color: Color) -> Option<GridColor> {
    match color {
        Color::Default => None,
        Color::Indexed(index) => Some(GridColor::Indexed(index)),
        Color::Rgb(r, g, b) => Some(GridColor::Spec(Rgb { r, g, b })),
    }
}

fn highlight(style: Style, cx: &App) -> HighlightStyle {
    let color =
        |color| grid_color(color).map(|color| crate::rendering::convert_color(&color, cx.theme()));
    HighlightStyle {
        color: color(style.fg).map(Into::into),
        background_color: color(style.bg),
        font_weight: style.bold.then_some(FontWeight::BOLD),
        underline: style.underline.then(|| UnderlineStyle {
            thickness: px(1.0),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn styled(line: &Line, cx: &App) -> StyledText {
    let mut start = 0;
    let highlights: Vec<_> = line
        .runs
        .iter()
        .filter_map(|(length, style)| {
            let range = start..start + length;
            start = range.end;
            (*style != Style::default()).then(|| (range, highlight(*style, cx)))
        })
        .collect();
    StyledText::new(line.text.clone()).with_highlights(highlights)
}

fn short_path(shell: &Shell) -> String {
    match shell.home() {
        Some(home) if shell.cwd.starts_with(&home) => {
            let rest = shell.cwd.strip_prefix(&home).unwrap_or(&shell.cwd);
            Path::new("~").join(rest).display().to_string()
        }
        _ => shell.cwd.display().to_string(),
    }
}

/// Whether `path` is a folder on this machine's disk.
fn is_local_dir(path: &Path) -> bool {
    use engine_fs::FsProvider as _;
    engine_fs::LocalFsProvider::new()
        .metadata(path)
        .is_ok_and(|meta| meta.is_dir)
}

/// The checked-out branch, read from the repository's `HEAD` file.
// The shell's directory is on the local disk, outside the project's virtual
// file system, so it is read through the local provider.
fn git_branch(directory: &Path) -> Option<SharedString> {
    use engine_fs::FsProvider as _;
    let disk = engine_fs::LocalFsProvider::new();
    let read =
        |path: &Path| -> Option<String> { String::from_utf8(disk.read_file(path).ok()?).ok() };
    let dot_git = directory
        .ancestors()
        .map(|ancestor| ancestor.join(".git"))
        .find(|path| disk.exists(path).unwrap_or(false))?;
    // In a worktree or submodule `.git` is a file naming the real directory.
    let git = match read(&dot_git) {
        Some(pointer) if !is_local_dir(&dot_git) => dot_git
            .parent()?
            .join(pointer.trim().strip_prefix("gitdir: ")?),
        _ => dot_git,
    };
    let head = read(&git.join("HEAD"))?;
    let head = head.trim();
    Some(match head.strip_prefix("ref: refs/heads/") {
        Some(branch) => branch.to_string().into(),
        None => head.chars().take(8).collect::<String>().into(),
    })
}

/// The characters that fit across the window, measured on text shaped as the
/// rows draw it.
fn visible_columns(family: &SharedString, size: f32, window: &Window) -> usize {
    let sample = TextRun {
        len: SAMPLE,
        font: font(family.clone()),
        color: gpui::black().into(),
        background_color: None,
        underline: None,
        strikethrough: None,
        letter_spacing: None,
    };
    let shaped =
        window
            .text_system()
            .shape_line("m".repeat(SAMPLE).into(), px(size), &[sample], None);
    let cell = shaped.width / SAMPLE as f32;
    let margins = px(STRIPE) + window.rem_size() * (ROW_PADDING * 2.0);
    let cells = (window.viewport_size().width - margins) / cell;
    (cells.floor() as usize).max(20)
}

fn monospace_font(cx: &App) -> SharedString {
    let installed = cx.text_system().all_font_names();
    FONTS
        .iter()
        .find(|wanted| installed.iter().any(|name| name == *wanted))
        .unwrap_or(&FONTS[0])
        .to_string()
        .into()
}

fn shorten(text: &str, length: usize) -> String {
    match text.char_indices().nth(length) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_string(),
    }
}

fn format_duration(time: Duration) -> String {
    if time < Duration::from_secs(1) {
        format!("{} ms", time.as_millis())
    } else {
        format!("{:.1} s", time.as_secs_f32())
    }
}

//! Terminal core using Alacritty's Term

use alacritty_terminal::{
    event::{Event as AlacTermEvent, EventListener, Notify, WindowSize},
    event_loop::{EventLoop, Msg, Notifier},
    grid::Dimensions,
    index::{Column, Line, Point as AlacPoint},
    sync::FairMutex,
    term::{cell::Cell, Config, RenderableCursor, TermMode},
    tty, Term,
};
use anyhow::{Context as _, Result};
use futures::channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender};
use gpui::*;
use pulsar_shell::typed::{LineTracker, Typed};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;

// Terminal key context (like Input's CONTEXT)
pub const TERMINAL_CONTEXT: &str = "Terminal";

// Terminal actions - Tab must be handled by action to prevent focus navigation
actions!(terminal, [SendTab, SendShiftTab,]);

/// Initialize terminal keybindings
pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("tab", SendTab, Some(TERMINAL_CONTEXT)),
        KeyBinding::new("shift-tab", SendShiftTab, Some(TERMINAL_CONTEXT)),
    ]);
}

/// What to run on the grid.
pub struct Program {
    pub name: String,
    pub path: String,
    pub args: Vec<String>,
    pub working_directory: PathBuf,
    pub env: std::collections::HashMap<String, String>,
}

/// Indexed cell (from Zed)
#[derive(Debug, Clone)]
pub struct IndexedCell {
    pub point: AlacPoint,
    pub cell: Cell,
}

impl std::ops::Deref for IndexedCell {
    type Target = Cell;

    fn deref(&self) -> &Self::Target {
        &self.cell
    }
}

/// Terminal content cache (from Zed)
#[derive(Clone)]
pub struct TerminalContent {
    pub cells: Vec<IndexedCell>,
    pub mode: TermMode,
    pub display_offset: usize,
    pub cursor: RenderableCursor,
    pub cursor_char: char,
    pub terminal_bounds: TerminalBounds,
}

impl Default for TerminalContent {
    fn default() -> Self {
        TerminalContent {
            cells: Default::default(),
            mode: Default::default(),
            display_offset: Default::default(),
            cursor: RenderableCursor {
                shape: alacritty_terminal::vte::ansi::CursorShape::Block,
                point: AlacPoint::new(Line(0), Column(0)),
            },
            cursor_char: Default::default(),
            terminal_bounds: Default::default(),
        }
    }
}

/// Events that flow upward from the terminal
#[derive(Clone, Debug)]
pub enum Event {
    TitleChanged,
    /// The program ended.
    Exited,
    Bell,
    Wakeup,
}

/// Terminal bounds for rendering
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TerminalBounds {
    pub cell_width: Pixels,
    pub line_height: Pixels,
    pub bounds: Bounds<Pixels>,
}

impl TerminalBounds {
    pub fn new(line_height: Pixels, cell_width: Pixels, bounds: Bounds<Pixels>) -> Self {
        TerminalBounds {
            cell_width,
            line_height,
            bounds,
        }
    }

    pub fn num_lines(&self) -> usize {
        (self.bounds.size.height / self.line_height).floor() as usize
    }

    pub fn num_columns(&self) -> usize {
        (self.bounds.size.width / self.cell_width).floor() as usize
    }
}

impl Default for TerminalBounds {
    fn default() -> Self {
        TerminalBounds::new(
            px(20.0),
            px(8.0),
            Bounds {
                origin: Point::default(),
                size: Size {
                    width: px(800.0),
                    height: px(600.0),
                },
            },
        )
    }
}

impl From<TerminalBounds> for WindowSize {
    fn from(val: TerminalBounds) -> Self {
        WindowSize {
            num_lines: val.num_lines() as u16,
            num_cols: val.num_columns() as u16,
            cell_width: f32::from(val.cell_width) as u16,
            cell_height: f32::from(val.line_height) as u16,
        }
    }
}

impl Dimensions for TerminalBounds {
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }

    fn screen_lines(&self) -> usize {
        self.num_lines()
    }

    fn columns(&self) -> usize {
        self.num_columns()
    }
}

/// Listener for Alacritty events
#[derive(Clone)]
pub struct ZedListener(pub UnboundedSender<AlacTermEvent>);

impl EventListener for ZedListener {
    fn send_event(&self, event: AlacTermEvent) {
        self.0.unbounded_send(event).ok();
    }
}

/// A single terminal session with PTY
pub struct TerminalSession {
    term: Arc<FairMutex<Term<ZedListener>>>,
    pty_tx: Notifier,
    _io_thread: Option<std::thread::JoinHandle<()>>,
    bounds: TerminalBounds,
    title: String,
    /// Where the program was started: `pulsar ...` lines run here.
    directory: PathBuf,
    pub last_content: TerminalContent, // Cache like Zed does
    events: VecDeque<AlacTermEvent>,   // Event queue
}

impl TerminalSession {
    pub fn new_with_sender(
        program: Program,
        events_tx: UnboundedSender<AlacTermEvent>,
    ) -> Result<Self> {
        // Create Alacritty configuration
        let config = Config {
            scrolling_history: crate::settings::current().scrollback_lines,
            ..Config::default()
        };

        // Create the terminal with default bounds
        let term = Term::new(
            config.clone(),
            &TerminalBounds::default(),
            ZedListener(events_tx.clone()),
        );

        let term = Arc::new(FairMutex::new(term));

        let name = program.name.clone();
        let directory = program.working_directory.clone();
        // Set up PTY options
        let pty_options = tty::Options {
            shell: Some(tty::Shell::new(program.path, program.args)),
            working_directory: Some(program.working_directory),
            drain_on_exit: true,
            env: program.env,
        };

        // Create PTY
        let pty = tty::new(&pty_options, TerminalBounds::default().into(), 0)
            .context("failed to create PTY")?;

        // Connect terminal and PTY via event loop
        let event_loop = EventLoop::new(
            term.clone(),
            ZedListener(events_tx),
            pty,
            true,  // drain_on_exit
            false, // hold
        )
        .context("failed to create event loop")?;

        let pty_tx = event_loop.channel();
        let _io_thread = event_loop.spawn();

        Ok(Self {
            term,
            pty_tx: Notifier(pty_tx),
            _io_thread: None,
            bounds: TerminalBounds::default(),
            title: name,
            directory,
            last_content: Default::default(),
            events: VecDeque::with_capacity(10),
        })
    }

    /// Set terminal size (from Zed)
    pub fn set_size(&mut self, new_bounds: TerminalBounds) {
        if self.last_content.terminal_bounds != new_bounds {
            self.bounds = new_bounds;
            self.last_content.terminal_bounds = new_bounds;
            let window_size = WindowSize::from(new_bounds);
            self.term.lock().resize(new_bounds);
            self.pty_tx.0.send(Msg::Resize(window_size)).ok();
        }
    }

    /// Sync terminal content (from Zed)
    pub fn sync(&mut self, _window: &mut Window, cx: &mut Context<Terminal>) {
        // Update last_content from terminal (EXACT Zed approach)
        let term = self.term.lock();
        let old_content = self.last_content.clone();
        self.last_content = Self::make_content(&term, &self.last_content);

        // Check if content actually changed to trigger repaint
        let content_changed = old_content.cells.len() != self.last_content.cells.len()
            || old_content.cursor.point != self.last_content.cursor.point;

        if content_changed {
            drop(term); // Release the lock before notifying
            cx.notify();
        }
    }

    /// Make terminal content from Alacritty term (from Zed - EXACT copy)
    fn make_content(
        term: &parking_lot::lock_api::MutexGuard<parking_lot::RawMutex, Term<ZedListener>>,
        last_content: &TerminalContent,
    ) -> TerminalContent {
        let content = term.renderable_content();

        // Pre-allocate with estimated size to reduce reallocations
        let estimated_size = content.display_iter.size_hint().0;
        let mut cells = Vec::with_capacity(estimated_size);

        cells.extend(content.display_iter.map(|ic| IndexedCell {
            point: ic.point,
            cell: ic.cell.clone(),
        }));

        // Get cursor char
        let cursor_char = {
            let cursor_point = content.cursor.point;
            cells
                .iter()
                .find(|ic| {
                    ic.point.line == cursor_point.line && ic.point.column == cursor_point.column
                })
                .map(|ic| ic.c)
                .unwrap_or(' ')
        };

        TerminalContent {
            cells,
            mode: content.mode,
            display_offset: content.display_offset,
            cursor: content.cursor,
            cursor_char,
            terminal_bounds: last_content.terminal_bounds, // Keep existing bounds
        }
    }

    /// Send input to the terminal
    pub fn send_input(&mut self, input: &str) {
        let bytes = input.as_bytes().to_vec();
        self.pty_tx.0.send(Msg::Input(bytes.into())).ok();
    }

    /// Draw `bytes` on the screen as if the program had printed them. The
    /// program is not told: it still thinks the cursor is where it left it.
    pub fn print(&mut self, bytes: &[u8]) {
        let mut parser = alacritty_terminal::vte::ansi::Processor::<
            alacritty_terminal::vte::ansi::StdSyncHandler,
        >::default();
        parser.advance(&mut *self.term.lock(), bytes);
    }

    /// Get the terminal for rendering
    pub fn term(&self) -> &Arc<FairMutex<Term<ZedListener>>> {
        &self.term
    }

    /// Process pending events (deprecated - events are now handled via subscribe)
    pub fn process_events(&mut self, _cx: &mut Context<Terminal>) -> Vec<Event> {
        // Events are now processed in the subscribe method
        Vec::new()
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn clear(&mut self) {
        // Clear the terminal by writing ANSI escape sequence
        self.send_input("\x1b[2J\x1b[H");
    }

    /// Scroll the terminal - from Zed
    pub fn scroll(&mut self, scroll: alacritty_terminal::grid::Scroll) {
        let mut term = self.term.lock();
        term.scroll_display(scroll);
    }

    /// Send mouse event to terminal - from Zed
    pub fn mouse_event(
        &mut self,
        point: AlacPoint,
        button: MouseButton,
        pressed: bool,
        sgr_mode: bool,
    ) {
        if sgr_mode {
            // SGR extended mouse mode (CSI < ... M or m)
            // Format: ESC[<button;x;y(M for press, m for release)
            let button_code: u8 = match button {
                MouseButton::Left => 0,
                MouseButton::Middle => 1,
                MouseButton::Right => 2,
                _ => return,
            };

            let x = point.column.0 + 1;
            let y = point.line.0 + 1;
            let event_char = if pressed { 'M' } else { 'm' };

            let sequence = format!("\x1b[<{};{};{}{}", button_code, x, y, event_char);
            self.send_input(&sequence);
        } else {
            // Simple mouse reporting for X10 mouse mode
            // Format: ESC[M<button><x+32><y+32>
            let button_code: u8 = match button {
                MouseButton::Left => {
                    if pressed {
                        0
                    } else {
                        3
                    }
                }
                MouseButton::Middle => {
                    if pressed {
                        1
                    } else {
                        3
                    }
                }
                MouseButton::Right => {
                    if pressed {
                        2
                    } else {
                        3
                    }
                }
                _ => return,
            };

            let x = (point.column.0 as u8 + 32 + 1);
            let y = (point.line.0 as u8 + 32 + 1);

            let bytes = vec![27, b'[', b'M', button_code + 32, x, y];
            self.pty_tx.notify(bytes);
        }
    }

    /// Send mouse move event to terminal - from Zed
    pub fn mouse_move_event(&mut self, point: AlacPoint, sgr_mode: bool) {
        if sgr_mode {
            // SGR extended mouse mode (CSI < ... M)
            // Format: ESC[<button;x;y M (button 35 is move with no button)
            let button_code: u8 = 35; // Move with no button
            let x = point.column.0 + 1;
            let y = point.line.0 + 1;

            let sequence = format!("\x1b[<{};{};{}M", button_code, x, y);
            self.send_input(&sequence);
        } else {
            // X10 mouse move report
            let button_code: u8 = 32 + 3; // Move with no button
            let x = (point.column.0 as u8 + 32 + 1);
            let y = (point.line.0 as u8 + 32 + 1);

            let bytes = vec![27, b'[', b'M', button_code, x, y];
            self.pty_tx.notify(bytes);
        }
    }

    /// Send mouse scroll event to terminal - for programs like btop
    pub fn mouse_scroll_event(&mut self, point: AlacPoint, scroll_up: bool) {
        // Mouse wheel report using SGR extended mode (CSI < ... M)
        // Button 64 = scroll up, 65 = scroll down
        let button = if scroll_up { 64 } else { 65 };
        let x = point.column.0 + 1;
        let y = point.line.0 + 1;

        // SGR extended mouse mode
        let sequence = format!("\x1b[<{};{};{}M", button, x, y);
        self.send_input(&sequence);
    }
}

/// A program on the character grid: a pseudo terminal and its screen.
pub struct Terminal {
    focus_handle: FocusHandle,
    session: TerminalSession,
    /// What is typed at the program's prompt, to catch `pulsar ...` lines.
    typed: LineTracker,
}

impl Terminal {
    /// Start `program`. This is separate from [`Terminal::new`] so a failure
    /// is reported before a view exists.
    pub fn start(program: Program) -> Result<(TerminalSession, UnboundedReceiver<AlacTermEvent>)> {
        let (events_tx, events_rx) = unbounded();
        let session = TerminalSession::new_with_sender(program, events_tx)?;
        Ok((session, events_rx))
    }

    pub fn new(
        session: TerminalSession,
        mut events_rx: UnboundedReceiver<AlacTermEvent>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.spawn(async move |terminal, cx| {
            use futures::StreamExt;
            while let Some(first) = events_rx.next().await {
                // Everything that arrives within a frame is drawn once.
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(4))
                    .await;
                let mut events = vec![first];
                while let Ok(event) = events_rx.try_recv() {
                    events.push(event);
                }
                let updated = terminal.update(cx, |terminal, cx| {
                    for event in events {
                        Self::process_terminal_event(&mut terminal.session, event, cx);
                    }
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();

        Self {
            focus_handle: cx.focus_handle(),
            session,
            typed: LineTracker::default(),
        }
    }

    /// Keys or text on their way to the program. A line starting with the word
    /// `pulsar` is an engine command, never the program's: when Enter ends one
    /// the program's line is cancelled (Ctrl+C), the command runs in the
    /// plugin's shell and its output is drawn on the screen, then Enter goes to
    /// the program so it shows its prompt again. Returns whether the input was
    /// taken.
    fn intercept(&mut self, input: &str, cx: &mut Context<Self>) -> bool {
        let full_screen = self
            .session
            .last_content
            .mode
            .contains(TermMode::ALT_SCREEN);
        let Typed::Engine(line) = self.typed.feed(input, full_screen) else {
            return false;
        };
        self.session.send_input("\x03");
        let directory = self.session.directory.clone();
        let (sender, done) = futures::channel::oneshot::channel();
        let spec = editor_task_queue::ThreadSpec::new(
            "terminal-pulsar",
            editor_task_queue::ThreadRole::Io,
        )
        .owner("pulsar.terminal");
        let spawned = editor_task_queue::spawn_thread(spec, move || {
            let host = crate::engine_commands::host();
            let (screen, _status) = pulsar_shell::typed::run_engine_line(&line, directory, host);
            let _ = sender.send(screen);
        });
        if let Err(error) = spawned {
            tracing::warn!("The terminal could not run an engine command: {error}");
            return true;
        }
        cx.spawn(async move |terminal, cx| {
            let screen = done.await.unwrap_or_default();
            // The program prints its own ^C and prompt first.
            cx.background_executor()
                .timer(std::time::Duration::from_millis(150))
                .await;
            let _ = terminal.update(cx, |terminal, cx| {
                // Start on a fresh line, over what the program drew.
                terminal.session.print(b"\x1b[2K\r");
                terminal.session.print(&screen);
                terminal.session.send_input("\r");
                cx.notify();
            });
        })
        .detach();
        true
    }

    /// Process a single terminal event.
    fn process_terminal_event(
        session: &mut TerminalSession,
        event: AlacTermEvent,
        cx: &mut Context<Terminal>,
    ) {
        match event {
            // The program asked the terminal a question; some wait for the answer.
            AlacTermEvent::PtyWrite(reply) => session.send_input(&reply),
            AlacTermEvent::Title(title) => {
                session.title = title;
                cx.notify();
            }
            AlacTermEvent::Exit | AlacTermEvent::ChildExit(_) => cx.emit(Event::Exited),
            AlacTermEvent::Wakeup | AlacTermEvent::Bell => cx.notify(),
            _ => {}
        }
    }

    /// End the program and its pseudo terminal.
    pub fn shutdown(&self) {
        // The event loop may already have ended with the program.
        self.session.pty_tx.0.send(Msg::Shutdown).ok();
    }

    pub fn active_session(&self) -> Option<&TerminalSession> {
        Some(&self.session)
    }

    pub fn active_session_mut(&mut self) -> Option<&mut TerminalSession> {
        Some(&mut self.session)
    }

    /// Scroll terminal up (into history) - from Zed
    pub fn scroll_up(&mut self, lines: usize, cx: &mut Context<Self>) {
        if let Some(session) = self.active_session_mut() {
            session.scroll(alacritty_terminal::grid::Scroll::Delta(lines as i32));
            // Immediately update content to reflect scroll position
            let term = session.term.lock();
            session.last_content = TerminalSession::make_content(&term, &session.last_content);
            drop(term);
            cx.notify();
        }
    }

    /// Scroll terminal down (towards bottom) - from Zed
    pub fn scroll_down(&mut self, lines: usize, cx: &mut Context<Self>) {
        if let Some(session) = self.active_session_mut() {
            session.scroll(alacritty_terminal::grid::Scroll::Delta(-(lines as i32)));
            // Immediately update content to reflect scroll position
            let term = session.term.lock();
            session.last_content = TerminalSession::make_content(&term, &session.last_content);
            drop(term);
            cx.notify();
        }
    }

    /// Mouse down event - from Zed
    pub fn mouse_down(
        &mut self,
        event: &MouseDownEvent,
        origin: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if let Some(session) = self.active_session_mut() {
            let position = event.position - origin;
            let point = grid_point(
                position,
                &session.last_content.terminal_bounds,
                session.last_content.display_offset,
            );

            // If terminal is in mouse mode, send mouse event to terminal
            if session
                .last_content
                .mode
                .intersects(TermMode::MOUSE_MODE | TermMode::SGR_MOUSE)
                && !event.modifiers.shift
            {
                let sgr_mode = session.last_content.mode.contains(TermMode::SGR_MOUSE);
                session.mouse_event(point, event.button, true, sgr_mode);
            }
            cx.notify();
        }
    }

    /// Mouse up event - from Zed
    pub fn mouse_up(
        &mut self,
        event: &MouseUpEvent,
        origin: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if let Some(session) = self.active_session_mut() {
            let position = event.position - origin;
            let point = grid_point(
                position,
                &session.last_content.terminal_bounds,
                session.last_content.display_offset,
            );

            // If terminal is in mouse mode, send mouse event to terminal
            if session
                .last_content
                .mode
                .intersects(TermMode::MOUSE_MODE | TermMode::SGR_MOUSE)
                && !event.modifiers.shift
            {
                let sgr_mode = session.last_content.mode.contains(TermMode::SGR_MOUSE);
                session.mouse_event(point, event.button, false, sgr_mode);
            }
            cx.notify();
        }
    }

    /// Mouse move event - from Zed
    pub fn mouse_move(&mut self, event: &MouseMoveEvent, origin: Point<Pixels>) {
        if let Some(session) = self.active_session_mut() {
            let position = event.position - origin;
            let point = grid_point(
                position,
                &session.last_content.terminal_bounds,
                session.last_content.display_offset,
            );

            // If terminal is in mouse mode, send mouse event to terminal
            if session
                .last_content
                .mode
                .intersects(TermMode::MOUSE_MODE | TermMode::SGR_MOUSE)
                && !event.modifiers.shift
            {
                let sgr_mode = session.last_content.mode.contains(TermMode::SGR_MOUSE);
                // Mouse move in mouse mode
                session.mouse_move_event(point, sgr_mode);
            }
        }
    }

    /// Mouse scroll event - for programs like btop
    pub fn mouse_scroll(
        &mut self,
        event: &ScrollWheelEvent,
        origin: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if let Some(session) = self.active_session_mut() {
            // Check if terminal is in mouse mode - if so, send scroll to the application
            if session
                .last_content
                .mode
                .intersects(TermMode::MOUSE_MODE | TermMode::SGR_MOUSE)
                && !event.modifiers.shift
            {
                // Terminal application wants mouse events - send scroll to it
                let position = event.position - origin;
                let point = grid_point(
                    position,
                    &session.last_content.terminal_bounds,
                    session.last_content.display_offset,
                );

                let delta_y = event.delta.pixel_delta(px(20.0)).y;
                if delta_y != px(0.0) {
                    session.mouse_scroll_event(point, delta_y > px(0.0));
                }
                cx.notify();
            } else {
                // Normal scroll - scroll the terminal display
                let delta_y = event.delta.pixel_delta(px(20.0)).y;
                let lines_to_scroll =
                    (delta_y / session.last_content.terminal_bounds.line_height).abs() as usize;

                if lines_to_scroll > 0 {
                    if delta_y > px(0.0) {
                        // Scroll up (into history)
                        self.scroll_up(lines_to_scroll, cx);
                    } else {
                        // Scroll down
                        self.scroll_down(lines_to_scroll, cx);
                    }
                }
            }
        }
    }

    pub fn handle_input(&mut self, text: &str, _window: &mut Window, cx: &mut Context<Self>) {
        if self.intercept(text, cx) {
            return;
        }
        if let Some(session) = self.active_session_mut() {
            session.send_input(text);
            cx.notify();
        }
    }

    /// Handle Tab key action (prevents focus navigation)
    pub fn send_tab(&mut self, _action: &SendTab, _window: &mut Window, cx: &mut Context<Self>) {
        // Use the keystroke system to properly handle tab
        let tab_keystroke = gpui::Keystroke::parse("tab").unwrap();
        self.try_keystroke(&tab_keystroke, false, cx);
    }

    /// Handle Shift+Tab key action (prevents focus navigation)
    pub fn send_shift_tab(
        &mut self,
        _action: &SendShiftTab,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Use the keystroke system to properly handle shift+tab
        let shift_tab_keystroke = gpui::Keystroke::parse("shift-tab").unwrap();
        self.try_keystroke(&shift_tab_keystroke, false, cx);
    }

    pub fn try_keystroke(
        &mut self,
        keystroke: &Keystroke,
        alt_is_meta: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let esc = super::mappings::keys::to_esc_str(
            keystroke,
            &self.session.last_content.mode,
            alt_is_meta,
        );
        // Convert keystroke to escape sequence (from Zed's to_esc_str)
        if let Some(esc) = &esc {
            if self.intercept(esc, cx) {
                cx.notify();
                return true;
            }
        }
        if let Some(session) = self.active_session_mut() {
            if let Some(esc) = esc {
                match esc {
                    std::borrow::Cow::Borrowed(string) => session.send_input(string),
                    std::borrow::Cow::Owned(string) => session.send_input(&string),
                };
                cx.notify();
                true
            } else {
                false
            }
        } else {
            false
        }
    }

    pub fn update_events(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(session) = self.active_session_mut() {
            // Update terminal size if needed
            // Sync terminal content
            session.sync(window, cx);
        }
    }
}

impl Focusable for Terminal {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<Event> for Terminal {}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl Render for Terminal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use super::terminal_element::TerminalElement;
        use ui::ActiveTheme;

        self.update_events(window, cx);
        let is_focused = self.focus_handle.is_focused(window);

        div()
            .size_full()
            .overflow_hidden()
            .bg(cx.theme().background)
            // Tab goes to the program instead of moving focus.
            .on_action(cx.listener(Terminal::send_tab))
            .on_action(cx.listener(Terminal::send_shift_tab))
            .child(TerminalElement::new(
                cx.entity().clone(),
                self.focus_handle.clone(),
                is_focused,
            ))
    }
}

/// Convert pixel position to grid point - from Zed
fn grid_point(
    position: Point<Pixels>,
    bounds: &TerminalBounds,
    display_offset: usize,
) -> AlacPoint {
    let col = (position.x / bounds.cell_width).floor() as usize;
    let line = (position.y / bounds.line_height).floor() as i32 - display_offset as i32;

    // Calculate max columns from bounds
    let max_col =
        ((bounds.bounds.size.width / bounds.cell_width).floor() as usize).saturating_sub(1);

    AlacPoint::new(Line(line), Column(col.min(max_col)))
}

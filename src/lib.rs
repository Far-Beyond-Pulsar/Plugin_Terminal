//! Terminal plugin: a terminal in its own window, opened from the status bar.
//! Commands and their output are blocks, typed in a text field and run by the
//! plugin's own shell (`pulsar_shell`); full-screen programs run on a
//! character grid.

rust_i18n::i18n!("locales", fallback = "en");

pub mod block_view;
pub mod engine_commands;
pub mod engine_highlight;
pub mod mappings;
pub mod rendering;
pub mod settings;
pub mod terminal_core;
pub mod terminal_element;
pub mod window;

use gpui::*;

pub use block_view::BlockTerminal;
pub use terminal_core::{Event as TerminalEvent, Terminal, TERMINAL_CONTEXT};
pub use terminal_element::TerminalElement;
pub use window::TerminalWindow;

// This plugin's descriptor (`pulsar-plugin.toml`): linking the crate installs it.
pulsar_plugins::installed!("pulsar-plugin.toml", build);

/// Everything the plugin registers: its settings and its status bar button.
pub fn build(p: &mut pulsar_plugins::PluginBuilder) {
    // Text registered in English, translated where shown (`locales/`).
    pulsar_plugins::translations!(p);
    // The terminal's preferences, in the Editor Settings window.
    p.add(pulsar_settings::plugin::PluginEditorSettings {
        origin: p.origin(),
        id: "",
        schema: settings::schema,
    });
    p.add(ui_shell::editor_tools::EditorToolRegistration {
        origin: p.origin(),
        id: "tool.terminal",
        label: || rust_i18n::t!("Terminal.Title").to_string(),
        icon: ui::IconName::SquareTerminal,
        order: 50,
        open: open_terminal_window,
        is_open: None,
        init: Some(init_ui),
    });
}

/// The terminal window's options: the window draws its own titlebar.
pub fn window_options() -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: point(px(150.0), px(150.0)),
            size: size(px(1000.0), px(700.0)),
        })),
        titlebar: Some(ui::TitleBar::title_bar_options()),
        kind: WindowKind::Normal,
        is_resizable: true,
        window_decorations: Some(WindowDecorations::Client),
        window_min_size: Some(size(px(600.0), px(400.0))),
        ..Default::default()
    }
}

fn open_terminal_window(_window: &mut Window, cx: &mut App) {
    if let Err(error) = open(cx) {
        plugin_editor_api::tracing::error!("Failed to open the terminal window: {error}");
    }
}

/// Open a terminal window with one tab.
pub fn open(cx: &mut App) -> anyhow::Result<()> {
    cx.open_window(window_options(), |window, cx| {
        let terminal = cx.new(|cx| TerminalWindow::new(window, cx));
        cx.new(|cx| ui::Root::new(terminal.into(), window, cx))
    })?;
    Ok(())
}

/// The terminal's one-time UI setup: its key bindings.
pub fn init_ui(cx: &mut App) {
    terminal_core::init(cx);
    block_view::init(cx);
    window::init(cx);
}

// The plugin as a library of its own, loaded by the editor from `plugins/editor`
// (`cargo build -p <this package> --release --features dll`).
#[cfg(feature = "dll")]
plugin_editor_api::export_library_plugin!();

//! Pulsar Terminal: the terminal plugin's window as an app of its own.

// No console window opens behind a release build.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use editor_terminal::TerminalWindow;
use gpui::*;

fn main() {
    // The framework's icons; the editor installs its own asset source.
    let app = Application::new().with_assets(ui::assets::Assets);
    app.run(|cx| {
        ui::init(cx);
        ui::themes::init(cx);
        ui::Theme::change(ui::ThemeMode::Dark, None, cx);
        editor_terminal::init_ui(cx);
        // Closing the last window ends the app.
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let opened = cx.open_window(editor_terminal::window_options(), |window, cx| {
            // The name the taskbar and Alt+Tab show.
            window.set_window_title("Pulsar Terminal");
            let terminal = cx.new(|cx| TerminalWindow::new(window, cx));
            cx.new(|cx| ui::Root::new(terminal.into(), window, cx))
        });
        if opened.is_err() {
            cx.quit();
        }
        cx.activate(true);
    });
}

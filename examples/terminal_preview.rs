//! The terminal window on its own, without the editor:
//! `cargo run -p editor_terminal --example terminal_preview`.

use gpui::*;

fn main() {
    // The framework's icons. The editor installs its own asset source at
    // startup; on its own, an app has none and every icon draws as nothing.
    let app = Application::new().with_assets(ui::assets::Assets);
    app.run(|cx| {
        ui::init(cx);
        ui::themes::init(cx);
        ui::Theme::change(ui::ThemeMode::Dark, None, cx);
        editor_terminal::init_ui(cx);
        if let Err(error) = editor_terminal::open(cx) {
            eprintln!("Failed to open the window: {error}");
        }
        cx.activate(true);
    });
}

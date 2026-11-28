//! The terminal window laid out headlessly.

use editor_terminal::TerminalWindow;
use gpui::{point, px, size, AppContext as _, Modifiers, TestAppContext};

#[gpui::test]
fn the_prompt_spans_the_window(cx: &mut TestAppContext) {
    cx.update(|cx| {
        ui::init(cx);
        editor_terminal::init_ui(cx);
    });
    let (_, cx) = cx.add_window_view(|window, cx| {
        let terminal = cx.new(|cx| TerminalWindow::new(window, cx));
        ui::Root::new(terminal.into(), window, cx)
    });
    for width in [1000.0, 600.0, 1600.0] {
        cx.simulate_resize(size(px(width), px(700.0)));
        cx.run_until_parked();
        let prompt = cx.debug_bounds("terminal-prompt").expect("a prompt");
        let input = cx.debug_bounds("terminal-input").expect("an input");
        println!("window {width}: prompt {prompt:?}\n input {input:?}");
        assert!(prompt.size.width > px(width - 20.0), "{prompt:?}");
        assert!(input.size.width > px(width - 60.0), "{input:?}");
        // The box drawn inside takes a click at its far end, so it fills it.
        for fraction in [0.05, 0.5, 0.97] {
            cx.update(|window, _| window.blur());
            cx.run_until_parked();
            let at = input.origin + point(input.size.width * fraction, input.size.height * 0.5);
            cx.simulate_click(at, Modifiers::default());
            let focused = cx.update(|window, cx| window.focused(cx).is_some());
            println!(" click at {fraction}: focused {focused}");
            assert!(focused, "no input at {fraction} of {width}");
        }
    }
}

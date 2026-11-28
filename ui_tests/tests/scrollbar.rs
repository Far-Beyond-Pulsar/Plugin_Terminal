//! The framework's scrollbar, driven through the terminal's output list: its
//! arrows, and the thumb and track between them.

use std::time::{Duration, Instant};

use editor_terminal::BlockTerminal;
use gpui::{
    point, px, size, AppContext as _, Entity, Modifiers, MouseButton, Pixels, Point,
    TestAppContext, VisualTestContext,
};

fn open(cx: &mut TestAppContext) -> (Entity<BlockTerminal>, &mut VisualTestContext) {
    cx.update(|cx| {
        ui::init(cx);
        editor_terminal::init_ui(cx);
        // Kept on screen, so the test does not race the way out.
        ui::Theme::global_mut(cx).scrollbar_show = ui::scroll::ScrollbarShow::Always;
    });
    let mut terminal = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| BlockTerminal::new(window, cx));
        terminal = Some(view.clone());
        ui::Root::new(view.into(), window, cx)
    });
    cx.simulate_resize(size(px(900.0), px(600.0)));
    let terminal = terminal.unwrap();
    cx.update(|window, cx| terminal.update(cx, |terminal, cx| terminal.focus(window, cx)));
    cx.run_until_parked();
    (terminal, cx)
}

fn run(terminal: &Entity<BlockTerminal>, cx: &mut VisualTestContext, command: &str) {
    cx.simulate_input(command);
    cx.simulate_keystrokes("enter");
    let started = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(5));
        cx.executor().advance_clock(Duration::from_millis(20));
        cx.run_until_parked();
        if !terminal.read_with(cx, |terminal, _| terminal.is_running()) {
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(20), "{command}");
    }
    cx.run_until_parked();
}

/// Draw frames until the scrollbar has finished sliding in.
fn settle(cx: &mut VisualTestContext) {
    std::thread::sleep(Duration::from_millis(220));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
}

fn offset(terminal: &Entity<BlockTerminal>, cx: &mut VisualTestContext) -> Pixels {
    terminal.read_with(cx, |terminal, _| terminal.scroll_position().0)
}

fn near(a: Pixels, b: Pixels) -> bool {
    (a - b).abs() < px(1.5)
}

fn press(cx: &mut VisualTestContext, at: Point<Pixels>) {
    cx.simulate_mouse_move(at, None, Modifiers::default());
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
}

fn release(cx: &mut VisualTestContext, at: Point<Pixels>) {
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
}

fn drag(cx: &mut VisualTestContext, from: Point<Pixels>, to: Point<Pixels>) {
    press(cx, from);
    // The scrollbar limits how often a drag moves it.
    std::thread::sleep(Duration::from_millis(20));
    cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::default());
    cx.run_until_parked();
    release(cx, to);
}

#[gpui::test]
fn arrows_step_and_repeat_and_the_thumb_spans_what_is_between_them(cx: &mut TestAppContext) {
    let (terminal, cx) = open(cx);
    for _ in 0..4 {
        run(&terminal, cx, "help; env");
    }
    settle(cx);
    let furthest = terminal.read_with(cx, |terminal, _| terminal.scroll_position().1);
    let list = terminal.read_with(cx, |terminal, _| terminal.list_bounds());
    assert!(furthest > px(600.0), "not enough output: {furthest:?}");
    assert!(near(offset(&terminal, cx), -furthest));

    // The scrollbar's 12px strip, and the 14px arrow at each end.
    let across = list.right() - px(6.0);
    let top = point(across, list.top() + px(7.0));
    let bottom = point(across, list.bottom() - px(7.0));

    // One press, one step.
    press(cx, top);
    release(cx, top);
    assert!(near(offset(&terminal, cx), -furthest + px(40.0)));
    // Released: nothing more happens.
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert!(near(offset(&terminal, cx), -furthest + px(40.0)));

    // Held: a step, a pause, then steady repeats until let go.
    press(cx, top);
    assert!(near(offset(&terminal, cx), -furthest + px(80.0)));
    cx.executor().advance_clock(Duration::from_millis(300));
    cx.run_until_parked();
    assert!(
        near(offset(&terminal, cx), -furthest + px(80.0)),
        "too soon"
    );
    for _ in 0..4 {
        cx.executor().advance_clock(Duration::from_millis(60));
        cx.run_until_parked();
    }
    let held = offset(&terminal, cx);
    assert!(held >= -furthest + px(200.0), "no repeat: {held:?}");
    release(cx, top);
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert!(near(offset(&terminal, cx), held));

    // The bottom arrow goes forward, and stops at the end.
    press(cx, bottom);
    release(cx, bottom);
    assert!(near(offset(&terminal, cx), held - px(40.0)));

    // A click on the track just past the top arrow jumps to the start.
    let near_top = point(across, list.top() + px(16.0));
    press(cx, near_top);
    release(cx, near_top);
    settle(cx);
    let at = offset(&terminal, cx);
    assert!(near(at, px(0.0)), "{at:?}");
    // At the start the top arrow has nowhere to go.
    press(cx, top);
    release(cx, top);
    assert!(near(offset(&terminal, cx), px(0.0)));

    // Dragging the thumb reaches both ends, between the arrows.
    let thumb = point(across, list.top() + px(14.0 + 20.0));
    drag(cx, thumb, point(across, list.bottom() + px(50.0)));
    settle(cx);
    let at = offset(&terminal, cx);
    assert!(near(at, -furthest), "{at:?} of {furthest:?}");
    let thumb = point(across, list.bottom() - px(14.0 + 20.0));
    drag(cx, thumb, point(across, list.top() - px(50.0)));
    let at = offset(&terminal, cx);
    assert!(near(at, px(0.0)), "{at:?}");
}

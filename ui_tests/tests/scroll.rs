//! Following new output must never override the user's own scrolling. The
//! input here is what a Windows trackpad sends: many small fractions of a line.

use std::time::{Duration, Instant};

use editor_terminal::BlockTerminal;
use gpui::{
    point, px, size, AppContext as _, Entity, Pixels, ScrollDelta, ScrollWheelEvent,
    TestAppContext, TouchPhase, VisualTestContext,
};

fn open(cx: &mut TestAppContext) -> (Entity<BlockTerminal>, &mut VisualTestContext) {
    cx.update(|cx| {
        ui::init(cx);
        editor_terminal::init_ui(cx);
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

/// Type `command`, and draw frames until it has finished.
fn run(terminal: &Entity<BlockTerminal>, cx: &mut VisualTestContext, command: &str) {
    cx.simulate_input(command);
    cx.simulate_keystrokes("enter");
    let started = Instant::now();
    loop {
        // The command runs on a real thread; frames run on the test clock.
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

/// How far the list is above its end, in pixels.
fn above_end(terminal: &Entity<BlockTerminal>, cx: &mut VisualTestContext) -> Pixels {
    let (offset, furthest) = terminal.read_with(cx, |terminal, _| terminal.scroll_position());
    furthest + offset
}

/// One trackpad event of `lines`; positive scrolls toward earlier output.
fn scroll(cx: &mut VisualTestContext, lines: f32) {
    cx.simulate_event(wheel(lines));
    cx.run_until_parked();
}

fn wheel(lines: f32) -> ScrollWheelEvent {
    ScrollWheelEvent {
        position: point(px(400.0), px(250.0)),
        delta: ScrollDelta::Lines(point(0.0, lines)),
        touch_phase: TouchPhase::Moved,
        ..Default::default()
    }
}

fn near(a: Pixels, b: f32) -> bool {
    (a - px(b)).abs() < px(1.5)
}

#[gpui::test]
fn scrolling_is_never_overridden(cx: &mut TestAppContext) {
    let (terminal, cx) = open(cx);
    for _ in 0..4 {
        run(&terminal, cx, "help; env");
    }
    let (_, furthest) = terminal.read_with(cx, |terminal, _| terminal.scroll_position());
    assert!(furthest > px(400.0), "not enough output: {furthest:?}");
    assert!(
        near(above_end(&terminal, cx), 0.0),
        "new output is followed"
    );
    let line = cx.update(|window, _| window.line_height());

    // Slow scrolling away from the end, under a pixel an event at first.
    let mut expected = 0.0;
    for step in [0.025, 0.025, 0.025, 0.042, 0.058, 0.067, 0.1, 0.125, 0.15] {
        scroll(cx, step);
        expected += step * f32::from(line);
        let at = above_end(&terminal, cx);
        assert!(
            near(at, expected),
            "pulled to {at:?}, input says {expected}"
        );
    }

    // Back down, stopping just short of the end: it stays where it was left.
    scroll(cx, 5.0);
    scroll(cx, -4.0);
    let left = above_end(&terminal, cx);
    assert!(left > px(10.0), "{left:?}");
    cx.executor().advance_clock(Duration::from_millis(200));
    cx.run_until_parked();
    assert_eq!(above_end(&terminal, cx), left);

    // New output while reading earlier lines does not move them...
    scroll(cx, 10.0);
    let offset = terminal.read_with(cx, |terminal, _| terminal.scroll_position().0);
    cx.update(|_, cx| terminal.update(cx, |_, cx| cx.notify()));
    cx.run_until_parked();
    let after = terminal.read_with(cx, |terminal, _| terminal.scroll_position().0);
    assert_eq!(after, offset);

    // ...but running a command goes back to the end.
    run(&terminal, cx, "help");
    assert!(near(above_end(&terminal, cx), 0.0));
}

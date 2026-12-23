//! The terminal window. Its tabs and new-tab button sit in the titlebar, and
//! each tab is one [`BlockTerminal`] with its own shell, directory, history
//! and output.

use gpui::prelude::FluentBuilder as _;
use gpui::*;
use rust_i18n::t;
use ui::button::{Button, ButtonVariants as _};
use ui::{h_flex, v_flex, ActiveTheme as _, Icon, IconName, Sizable as _, TitleBar};

use crate::block_view::{BlockTerminal, BlockTerminalEvent};

actions!(terminal_window, [NewTab, CloseTab, NextTab, PreviousTab]);

const CONTEXT: &str = "TerminalWindow";
const TAB_WIDTH: f32 = 180.0;
/// Room kept free beside the tabs for dragging the window.
const DRAG_SPACE: f32 = 80.0;

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-shift-t", NewTab, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-w", CloseTab, Some(CONTEXT)),
        KeyBinding::new("ctrl-tab", NextTab, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-tab", PreviousTab, Some(CONTEXT)),
    ]);
}

struct OpenTab {
    view: Entity<BlockTerminal>,
    /// Redraws the tab strip when the tab's title changes.
    _changes: Subscription,
    _events: Subscription,
}

pub struct TerminalWindow {
    tabs: Vec<OpenTab>,
    active: usize,
    strip: ScrollHandle,
}

/// The titlebar moves the window when pressed; what sits on it must keep its
/// own clicks.
fn keep_clicks(element: Div) -> Div {
    element
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .occlude()
}

impl TerminalWindow {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            tabs: Vec::new(),
            active: 0,
            strip: ScrollHandle::new(),
        };
        this.add_tab(window, cx);
        this
    }

    fn add_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.new(|cx| BlockTerminal::new(window, cx));
        let changes = cx.observe(&view, |_, _, cx| cx.notify());
        let events = cx.subscribe_in(&view, window, |this, view, event, window, cx| {
            let BlockTerminalEvent::Closed = event;
            if let Some(index) = this.tabs.iter().position(|tab| &tab.view == view) {
                this.close_tab(index, window, cx);
            }
        });
        self.tabs.push(OpenTab {
            view,
            _changes: changes,
            _events: events,
        });
        self.select(self.tabs.len() - 1, window, cx);
    }

    fn select(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        self.active = index;
        self.strip.scroll_to_item(index);
        tab.view.update(cx, |view, cx| view.focus(window, cx));
        cx.notify();
    }

    /// Close a tab, ending what it runs. Closing the last one closes the
    /// window.
    fn close_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.tabs.len() {
            return;
        }
        self.tabs.remove(index);
        if self.tabs.is_empty() {
            window.remove_window();
            return;
        }
        let active = if index < self.active {
            self.active - 1
        } else {
            self.active.min(self.tabs.len() - 1)
        };
        self.select(active, window, cx);
    }

    /// Select the tab `by` places to the right, wrapping around.
    fn step(&mut self, by: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tabs.is_empty() {
            self.select((self.active + by) % self.tabs.len(), window, cx);
        }
    }

    fn render_tab(&self, index: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let active = index == self.active;
        let title = self.tabs[index].view.read(cx).title();
        let theme = cx.theme();
        let (background, foreground, hover) = if active {
            (theme.background, theme.foreground, theme.background)
        } else {
            (theme.transparent, theme.muted_foreground, theme.secondary)
        };
        let border = theme.border;
        let close = Button::new(("close-tab", index))
            .ghost()
            .xsmall()
            .icon(IconName::Close)
            .tooltip(t!("Terminal.CloseTab").to_string())
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.close_tab(index, window, cx);
            }));
        keep_clicks(h_flex())
            .flex_shrink()
            .w(px(TAB_WIDTH))
            .min_w(px(90.0))
            .h(px(28.0))
            .pl_2()
            .pr_1()
            .gap_2()
            .items_center()
            .rounded_t(px(6.0))
            .bg(background)
            .text_color(foreground)
            .text_size(px(12.0))
            .when(active, |tab| {
                tab.border_1().border_b_0().border_color(border)
            })
            .id(("terminal-tab", index))
            .cursor_pointer()
            .hover(move |tab| tab.bg(hover))
            .on_click(cx.listener(move |this, _, window, cx| this.select(index, window, cx)))
            // A middle click closes, as in browsers.
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _, window, cx| this.close_tab(index, window, cx)),
            )
            .child(Icon::new(IconName::SquareTerminal).size(px(14.0)))
            .child(div().flex_1().min_w_0().truncate().child(title))
            .child(close)
    }

    /// The tabs and the new-tab button, as the titlebar's content.
    fn render_titlebar(&self, cx: &mut Context<Self>) -> TitleBar {
        let tabs: Vec<_> = (0..self.tabs.len())
            .map(|index| self.render_tab(index, cx).into_any_element())
            .collect();
        let new_tab = keep_clicks(div()).flex_none().child(
            Button::new("new-tab")
                .ghost()
                .small()
                .icon(IconName::Plus)
                .tooltip(t!("Terminal.NewTab").to_string())
                .on_click(cx.listener(|this, _, window, cx| this.add_tab(window, cx))),
        );
        TitleBar::new().child(
            h_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .items_end()
                .gap_1()
                .pr(px(DRAG_SPACE))
                .child(
                    h_flex()
                        .id("terminal-tabs")
                        .min_w_0()
                        .h_full()
                        .items_end()
                        .gap_1()
                        .overflow_x_scroll()
                        .track_scroll(&self.strip)
                        .children(tabs),
                )
                // Right after the last tab, and never scrolled out of reach.
                .child(h_flex().flex_none().h_full().items_center().child(new_tab)),
        )
    }
}

impl Render for TerminalWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.tabs.get(self.active).map(|tab| tab.view.clone());
        v_flex()
            .key_context(CONTEXT)
            .on_action(cx.listener(|this, _: &NewTab, window, cx| this.add_tab(window, cx)))
            .on_action(
                cx.listener(|this, _: &CloseTab, window, cx| {
                    this.close_tab(this.active, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &NextTab, window, cx| this.step(1, window, cx)))
            .on_action(cx.listener(|this, _: &PreviousTab, window, cx| {
                this.step(this.tabs.len().saturating_sub(1), window, cx)
            }))
            .size_full()
            .bg(cx.theme().background)
            .child(self.render_titlebar(cx))
            .child(div().flex_1().min_h_0().children(active))
    }
}

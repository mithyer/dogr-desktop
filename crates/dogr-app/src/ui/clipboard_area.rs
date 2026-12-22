//! The clipboard panel's place in the window: its button left of the search button, its shortcut, the panel laid over the
//! window with a dimmed backdrop, and what the panel asks of the window (show a picture, paste into the chosen pane).
//! The panel itself is `clip_panel.rs`; where an item is kept is `clip_store.rs`. See `docs/design.md`, "Clipboard".
// TEST: none; checked in a real window (docs/design.md, "Clipboard")
use super::*;
use crate::clip_panel::{ClipEvent, ClipMachine, ClipPanel};

actions!(
    clipboard,
    [
        /// Opens the clipboard panel (or closes it when it is open).
        OpenClipboard
    ]
);

/// The panel's key in the machine list for this computer: every core of this computer shares one clipboard (the folder
/// in the person's home), so they are one entry.
const HERE: &str = "";

/// Binds the keys of the clipboard: the shortcut that opens it, and the panel's own keys.
///
/// The shortcut is Cmd+Shift+V on macOS. Elsewhere Ctrl+Shift+V is the terminal's paste, so Ctrl+Shift+B is used there.
///
/// # Parameters
/// - `cx`: the application.
pub(super) fn bind_keys(cx: &mut App) {
    let open = if cfg!(target_os = "macos") {
        "cmd-shift-v"
    } else {
        "ctrl-shift-b"
    };
    cx.bind_keys([KeyBinding::new(open, OpenClipboard, None)]);
    crate::clip_panel::bind_keys(cx);
}

/// The shortcut as the hover hint writes it.
///
/// # Parameters
/// - `mac`: whether the macOS rule applies.
fn shortcut(mac: bool) -> &'static str {
    if mac { "Cmd+Shift+V" } else { "Ctrl+Shift+B" }
}

/// The open panel and what keeps its events coming.
pub(super) struct ClipOpen {
    /// The panel.
    pub(super) panel: Entity<ClipPanel>,
    /// The subscription to its events (dropped with the panel).
    _events: Subscription,
}

impl DogrApp {
    /// The clipboard button at the right end of the terminal column's bar, left of the magnifier.
    ///
    /// # Parameters
    /// - `cx`: the view context (the hover hint and the click handler).
    pub(super) fn clipboard_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = &self.palette;
        div()
            .id("open-clipboard")
            .size(self.ui(22.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_sm()
            .text_color(p.muted)
            .hover(|s| s.bg(p.hover).text_color(p.foreground))
            .cursor_pointer()
            .tip_keys(
                self,
                cx,
                "open-clipboard",
                t("clipboard.open"),
                Some(shortcut(cfg!(target_os = "macos")).into()),
            )
            .on_click(cx.listener(|this, _, window, cx| this.toggle_clipboard(window, cx)))
            .child(crate::icons::clipboard_icon().size_4())
    }

    /// Opens the panel, or asks it to close when it is open (the button and the shortcut).
    ///
    /// # Parameters
    /// - `window`: the window.
    /// - `cx`: the view context.
    pub(super) fn toggle_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(open) = &self.clip {
            open.panel
                .update(cx, |panel, cx| panel.request_close(window, cx));
            return;
        }
        // A big picture on show keeps the keyboard.
        if self.preview.is_some() {
            return;
        }
        self.clear_hover(cx);
        self.close_pop(cx);
        self.close_search(cx);
        let machines = self.clip_machines();
        let chosen = self.chosen_clip_machine();
        let current = chosen
            .as_ref()
            .and_then(|key| machines.iter().position(|m| m.key == *key))
            .unwrap_or(0);
        let palette = self.palette.clone();
        let panel = cx.new(|cx| ClipPanel::new(machines, current, chosen, palette, window, cx));
        let events = cx.subscribe_in(&panel, window, |this, _, event: &ClipEvent, window, cx| {
            this.clipboard_event(event, window, cx)
        });
        panel.update(cx, |panel, cx| panel.focus(window, cx));
        self.clip = Some(ClipOpen {
            panel,
            _events: events,
        });
        cx.notify();
    }

    /// The machines the panel offers: this computer first (one entry for all its cores), then every other machine that
    /// answers, in the order of the window.
    fn clip_machines(&self) -> Vec<ClipMachine> {
        let world = &self.model.world;
        let here = world
            .machines
            .iter()
            .filter(|m| m.is_on_this_computer())
            .min_by_key(|m| !m.is_this_computer());
        let mut list = vec![ClipMachine {
            key: HERE.to_owned(),
            title: here.map_or_else(
                || t("desktop.machines.route.local").to_string(),
                |m| self.machine_title(m),
            ),
            store: crate::clip_store::Store::local(),
        }];
        for machine in world
            .machines
            .iter()
            .filter(|m| !m.is_on_this_computer() && m.connected())
        {
            list.push(ClipMachine {
                key: machine.key(),
                title: self.machine_title(machine),
                store: self
                    .exec_handle(&machine.id)
                    .map(|handle| crate::clip_store::Store::remote(handle, machine.id.clone())),
            });
        }
        list
    }

    /// The panel's key for the machine of the chosen pane (the floating window first, as for the keyboard).
    ///
    /// # Returns
    /// The key; `None` when no pane is chosen.
    fn chosen_clip_machine(&self) -> Option<String> {
        let address = self
            .float_here()
            .filter(|float| !float.address.is_empty())
            .map(|float| float.address.clone())
            .or_else(|| self.model.selection.pane.clone())?;
        let (machine, _) = self.model.world.terminal(&address)?;
        Some(if machine.is_on_this_computer() {
            HERE.to_owned()
        } else {
            machine.key()
        })
    }

    /// Does what the panel asks.
    ///
    /// # Parameters
    /// - `event`: the request.
    /// - `window`: the window.
    /// - `cx`: the view context.
    fn clipboard_event(&mut self, event: &ClipEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            ClipEvent::Close => self.close_clipboard(cx),
            ClipEvent::Preview(bytes) => self.show_picture_bytes(bytes.clone(), window, cx),
            ClipEvent::Paste(text) => {
                // The panel offers it only for the chosen pane's machine; it goes in as a paste (bracketed when the
                // program asked for that), and the terminal gets the keyboard back.
                if let Some(view) = self.chosen_view().cloned() {
                    let text = text.clone();
                    view.update(cx, |view, cx| view.paste_text(&text, cx));
                }
                self.close_clipboard(cx);
            }
        }
    }

    /// Takes the panel away and gives the keyboard back to the terminal.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    pub(super) fn close_clipboard(&mut self, cx: &mut Context<Self>) {
        if self.clip.take().is_some() {
            self.focus_pending = true;
            cx.notify();
        }
    }

    /// Gives the keyboard back to the panel (the big picture over it closed).
    ///
    /// # Parameters
    /// - `window`: the window.
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// `true` when the panel is open and took it.
    pub(super) fn refocus_clipboard(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(open) = &self.clip else {
            return false;
        };
        open.panel.update(cx, |panel, cx| panel.focus(window, cx));
        true
    }

    /// The panel over the window with the backdrop that asks it to close when pressed; `None` while it is closed.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    pub(super) fn clipboard_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.clip.as_ref()?;
        let panel = open.panel.clone();
        Some(
            div()
                .id("clipboard-backdrop")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(self.palette.canvas.opacity(0.45))
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, window, cx| {
                        if let Some(open) = &this.clip {
                            open.panel
                                .update(cx, |panel, cx| panel.request_close(window, cx));
                        }
                    }),
                )
                .child(
                    div()
                        // Size directly against the full-window backdrop so percentage dimensions track both large
                        // monitors and narrow windows while keeping a slim margin to click outside and close.
                        .w(relative(0.94))
                        .h(relative(0.92))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(panel),
                )
                .into_any_element(),
        )
    }
}

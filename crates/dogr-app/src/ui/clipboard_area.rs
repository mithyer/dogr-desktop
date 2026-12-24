//! The clipboard panel's place in the window: its button left of the search button, its shortcut, the modeless
//! floating panel over the window (draggable by its header, resizable on all four edges and corners within safe
//! bounds, persisted to `settings.json`), and what the panel asks of the window (show a picture, paste into the chosen
//! pane, drag/reset bounds, remember its internal split width).
//! The panel itself is `clip_panel.rs`; its pure geometry rules are in `clip_bounds.rs`; where an item is kept is
//! `clip_store.rs`. See `docs/design.md`, "Clipboard".
// TEST: geometry and persistence in clip_bounds::tests and settings::tests; window drag/resize checked in a real window (docs/design.md, "Clipboard")
use super::terminal_area::NoGhost;
use super::*;
use crate::clip_bounds::{self, ClipLayout, Rect, ResizeEdge, Viewport};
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

/// Total thickness of each edge resize handle in logical pixels.
const EDGE_THICK: f32 = 6.0;

/// How many logical pixels each edge handle extends outside the panel border (the remaining 2 px sit on the border so
/// inner buttons and scrollbars are never shadowed).
const EDGE_OUT: f32 = 4.0;

/// Side of each corner resize handle in logical pixels.
const CORNER_SIZE: f32 = 10.0;

/// How many logical pixels each corner handle extends outside the panel border (leaves 6 px inward, clear of the
/// 12 px horizontal header padding and close button).
const CORNER_OUT: f32 = 4.0;

/// Drag payload emitted by the eight edge/corner resize handles around the floating clipboard panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ClipResizeDrag(pub(super) ResizeEdge);

/// Snapshot recorded when a move or resize drag starts on the floating clipboard panel.
#[derive(Clone, Copy, Debug)]
struct DragOrigin {
    /// Clamped panel rectangle at the moment the drag began.
    rect: Rect,
    /// Pointer position in window coordinates when the drag began.
    start: Point<Pixels>,
}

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

/// The GPUI resize cursor matching a clipboard panel edge or corner.
///
/// # Parameters
/// - `edge`: the edge or corner handle.
fn resize_cursor(edge: ResizeEdge) -> CursorStyle {
    match edge {
        ResizeEdge::Top | ResizeEdge::Bottom => CursorStyle::ResizeUpDown,
        ResizeEdge::Left | ResizeEdge::Right => CursorStyle::ResizeLeftRight,
        ResizeEdge::TopLeft | ResizeEdge::BottomRight => CursorStyle::ResizeUpLeftDownRight,
        ResizeEdge::TopRight | ResizeEdge::BottomLeft => CursorStyle::ResizeUpRightDownLeft,
    }
}

/// The open floating panel, its geometry and what keeps its events coming.
pub(super) struct ClipOpen {
    /// The panel.
    pub(super) panel: Entity<ClipPanel>,
    /// Current floating rectangle (clamped against the live window viewport on draw).
    rect: Rect,
    /// Snapshot captured when a move or edge-resize drag started.
    drag: Option<DragOrigin>,
    /// Whether the panel moved or resized during the current gesture and needs to be saved on release.
    dirty: bool,
    /// The subscription to its events (dropped with the panel).
    _events: Subscription,
}

impl DogrApp {
    /// The main window viewport available to the floating clipboard panel, leaving room below macOS's transparent
    /// title strip when not full screen.
    ///
    /// # Parameters
    /// - `window`: the main window.
    fn clip_viewport(window: &Window) -> Viewport {
        let size = window.viewport_size();
        let top_inset = if chrome_area::OWN_EDGE && !window.is_fullscreen() {
            clip_bounds::TOP_MARGIN_OWN_EDGE
        } else {
            clip_bounds::EDGE_MARGIN
        };
        Viewport {
            width: f32::from(size.width),
            height: f32::from(size.height),
            top_inset,
        }
    }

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
        let viewport = Self::clip_viewport(window);
        let rect = self
            .settings
            .clipboard_layout
            .map(|saved| clip_bounds::clamp_rect(saved.rect(), viewport))
            .unwrap_or_else(|| clip_bounds::default_rect(viewport));
        let list_width = self
            .settings
            .clipboard_layout
            .and_then(|saved| saved.list_width)
            .unwrap_or(clip_bounds::DEFAULT_LIST_WIDTH);
        let remembered = self.settings.clipboard_selected.clone();
        let palette = self.palette.clone();
        let panel = cx.new(|cx| {
            ClipPanel::new(
                machines, current, chosen, palette, list_width, rect.width, remembered, window, cx,
            )
        });
        let events = cx.subscribe_in(&panel, window, |this, _, event: &ClipEvent, window, cx| {
            this.clipboard_event(event, window, cx)
        });
        panel.update(cx, |panel, cx| panel.focus(window, cx));
        self.clip = Some(ClipOpen {
            panel,
            rect,
            drag: None,
            dirty: false,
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
                // The panel closes itself once what was typed is written.
                if let Some(open) = &self.clip {
                    open.panel
                        .update(cx, |panel, cx| panel.request_close(window, cx));
                }
            }
            ClipEvent::MoveStart(start) => self.start_clip_drag(*start, window),
            ClipEvent::ResetBounds => self.reset_clip_bounds(window, cx),
            ClipEvent::ListWidth(width) => self.save_clip_list_width(*width, window, cx),
            ClipEvent::Selected { machine, item } => {
                self.save_clip_selected(machine, item.as_deref());
            }
        }
    }

    /// Persists the last opened saved clipboard item id for one machine in `settings.json` when it changes.
    ///
    /// # Parameters
    /// - `machine`: machine key (`""` for this computer, `<conn>|<machine>` for a remote machine).
    /// - `item`: saved item id to remember, or `None` to clear.
    fn save_clip_selected(&mut self, machine: &str, item: Option<&str>) {
        let changed = match item {
            Some(id) => {
                let is_same = self
                    .settings
                    .clipboard_selected
                    .get(machine)
                    .is_some_and(|saved| saved == id);
                if is_same {
                    false
                } else {
                    self.settings
                        .clipboard_selected
                        .insert(machine.to_owned(), id.to_owned());
                    self.settings.clipboard_selected = crate::settings::clean_clipboard_selected(
                        std::mem::take(&mut self.settings.clipboard_selected),
                    );
                    true
                }
            }
            None => self.settings.clipboard_selected.remove(machine).is_some(),
        };
        if changed {
            self.save_settings();
        }
    }

    /// Records the panel's current clamped rectangle and starting pointer position at the start of a move or resize.
    ///
    /// # Parameters
    /// - `start`: pointer coordinate in window space when the drag began.
    /// - `window`: the main window.
    fn start_clip_drag(&mut self, start: Point<Pixels>, window: &Window) {
        let viewport = Self::clip_viewport(window);
        if let Some(open) = &mut self.clip {
            let rect = clip_bounds::clamp_rect(open.rect, viewport);
            open.rect = rect;
            open.drag = Some(DragOrigin { rect, start });
        }
    }

    /// Moves the floating clipboard panel during a header drag, clamped strictly within the main window.
    ///
    /// # Parameters
    /// - `position`: current pointer coordinate in window space.
    /// - `window`: the main window.
    /// - `cx`: the view context.
    pub(super) fn drag_clip_move(
        &mut self,
        position: Point<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let viewport = Self::clip_viewport(window);
        let Some(open) = &mut self.clip else {
            return;
        };
        let origin = *open.drag.get_or_insert_with(|| DragOrigin {
            rect: clip_bounds::clamp_rect(open.rect, viewport),
            start: position,
        });
        let delta_x = f32::from(position.x - origin.start.x);
        let delta_y = f32::from(position.y - origin.start.y);
        let next = clip_bounds::moved(origin.rect, delta_x, delta_y, viewport);
        if next != open.rect {
            open.rect = next;
            open.dirty = true;
            cx.notify();
        }
    }

    /// Resizes the floating clipboard panel during an edge or corner drag, keeping opposite edges anchored and
    /// respecting the panel's min/max and viewport bounds.
    ///
    /// # Parameters
    /// - `edge`: which edge or corner handle is being dragged.
    /// - `position`: current pointer coordinate in window space.
    /// - `window`: the main window.
    /// - `cx`: the view context.
    pub(super) fn drag_clip_resize(
        &mut self,
        edge: ResizeEdge,
        position: Point<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let viewport = Self::clip_viewport(window);
        let Some(open) = &mut self.clip else {
            return;
        };
        let origin = *open.drag.get_or_insert_with(|| DragOrigin {
            rect: clip_bounds::clamp_rect(open.rect, viewport),
            start: position,
        });
        let delta_x = f32::from(position.x - origin.start.x);
        let delta_y = f32::from(position.y - origin.start.y);
        let next = clip_bounds::resized(origin.rect, edge, delta_x, delta_y, viewport);
        if next != open.rect {
            open.rect = next;
            open.dirty = true;
            let width = next.width;
            open.panel
                .update(cx, |panel, cx| panel.set_panel_width(width, cx));
            cx.notify();
        }
    }

    /// Restores the floating clipboard panel to its default centred size and persists the reset.
    ///
    /// # Parameters
    /// - `window`: the main window.
    /// - `cx`: the view context.
    fn reset_clip_bounds(&mut self, window: &Window, cx: &mut Context<Self>) {
        let viewport = Self::clip_viewport(window);
        let rect = clip_bounds::default_rect(viewport);
        let Some(open) = &mut self.clip else {
            return;
        };
        open.rect = rect;
        open.drag = None;
        open.dirty = false;
        let list_width = open.panel.read(cx).list_width();
        open.panel
            .update(cx, |panel, cx| panel.set_panel_width(rect.width, cx));
        self.persist_clip_layout(rect, list_width);
        cx.notify();
    }

    /// Persists a changed internal list column width alongside the current panel geometry.
    ///
    /// # Parameters
    /// - `list_width`: preferred list column width in logical pixels.
    /// - `window`: the main window.
    /// - `cx`: the view context.
    fn save_clip_list_width(&mut self, list_width: f32, window: &Window, _cx: &mut Context<Self>) {
        let viewport = Self::clip_viewport(window);
        let Some(open) = &self.clip else {
            return;
        };
        let rect = clip_bounds::clamp_rect(open.rect, viewport);
        self.persist_clip_layout(rect, list_width);
    }

    /// Writes the floating clipboard panel's layout into `settings.json` when it differs from the saved one.
    ///
    /// # Parameters
    /// - `rect`: the outer panel rectangle.
    /// - `list_width`: preferred width of the internal list column.
    fn persist_clip_layout(&mut self, rect: Rect, list_width: f32) {
        let layout = ClipLayout::from_rect(rect, Some(list_width)).valid();
        if self.settings.clipboard_layout != layout {
            self.settings.clipboard_layout = layout;
            self.save_settings();
        }
    }

    /// Keeps the open modeless clipboard panel in sync with the live viewport and the currently selected terminal pane,
    /// and flushes any finished move/resize drag to `settings.json`.
    ///
    /// # Parameters
    /// - `window`: the main window.
    /// - `cx`: the view context.
    pub(super) fn sync_clipboard(&mut self, window: &Window, cx: &mut Context<Self>) {
        let chosen = self.chosen_clip_machine();
        let viewport = Self::clip_viewport(window);
        let Some(open) = &mut self.clip else {
            return;
        };
        let clamped = clip_bounds::clamp_rect(open.rect, viewport);
        let panel = open.panel.clone();
        panel.update(cx, |panel, cx| {
            panel.set_panel_width(clamped.width, cx);
            panel.set_paste_machine(chosen, cx);
        });
        if !cx.has_active_drag() {
            open.drag = None;
            if open.dirty {
                open.dirty = false;
                let list_width = panel.read(cx).list_width();
                self.persist_clip_layout(clamped, list_width);
            }
        }
    }

    /// Takes the panel away and gives the keyboard back to the terminal.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    pub(super) fn close_clipboard(&mut self, cx: &mut Context<Self>) {
        if self.clip.take().is_some() {
            self.clip_focus_pending = false;
            self.focus_pending = true;
            cx.notify();
        }
    }

    /// Gives the keyboard back to the panel (after a big picture preview opened from it closes).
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

    /// One invisible resize handle laid along an edge or corner of the floating clipboard panel.
    ///
    /// # Parameters
    /// - `edge`: which edge or corner this handle controls.
    /// - `cx`: the view context.
    fn clip_resize_handle(&self, edge: ResizeEdge, cx: &mut Context<Self>) -> AnyElement {
        let inset = CORNER_SIZE - CORNER_OUT;
        let id = SharedString::from(format!("clip-resize-{edge:?}"));
        let handle = div()
            .id(id)
            .absolute()
            .cursor(resize_cursor(edge))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.start_clip_drag(ev.position, window);
                }),
            )
            .on_drag(ClipResizeDrag(edge), |_, _, _, cx| cx.new(|_| NoGhost));
        let positioned = match edge {
            ResizeEdge::Top => handle
                .top(px(-EDGE_OUT))
                .left(px(inset))
                .right(px(inset))
                .h(px(EDGE_THICK)),
            ResizeEdge::Bottom => handle
                .bottom(px(-EDGE_OUT))
                .left(px(inset))
                .right(px(inset))
                .h(px(EDGE_THICK)),
            ResizeEdge::Left => handle
                .left(px(-EDGE_OUT))
                .top(px(inset))
                .bottom(px(inset))
                .w(px(EDGE_THICK)),
            ResizeEdge::Right => handle
                .right(px(-EDGE_OUT))
                .top(px(inset))
                .bottom(px(inset))
                .w(px(EDGE_THICK)),
            ResizeEdge::TopLeft => handle
                .top(px(-CORNER_OUT))
                .left(px(-CORNER_OUT))
                .w(px(CORNER_SIZE))
                .h(px(CORNER_SIZE)),
            ResizeEdge::TopRight => handle
                .top(px(-CORNER_OUT))
                .right(px(-CORNER_OUT))
                .w(px(CORNER_SIZE))
                .h(px(CORNER_SIZE)),
            ResizeEdge::BottomLeft => handle
                .bottom(px(-CORNER_OUT))
                .left(px(-CORNER_OUT))
                .w(px(CORNER_SIZE))
                .h(px(CORNER_SIZE)),
            ResizeEdge::BottomRight => handle
                .bottom(px(-CORNER_OUT))
                .right(px(-CORNER_OUT))
                .w(px(CORNER_SIZE))
                .h(px(CORNER_SIZE)),
        };
        positioned.into_any_element()
    }

    /// The modeless floating clipboard panel positioned inside the window, with its eight edge/corner resize handles;
    /// `None` while closed. Clicks outside the panel pass straight through to the terminal and side columns below.
    ///
    /// # Parameters
    /// - `window`: the main window (for viewport clamping).
    /// - `cx`: the view context.
    pub(super) fn clipboard_view(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.clip.as_ref()?;
        let rect = clip_bounds::clamp_rect(open.rect, Self::clip_viewport(window));
        Some(
            div()
                .id("clipboard-floating")
                .absolute()
                .left(px(rect.x))
                .top(px(rect.y))
                .w(px(rect.width))
                .h(px(rect.height))
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .child(open.panel.clone())
                .children(
                    ResizeEdge::ALL
                        .into_iter()
                        .map(|edge| self.clip_resize_handle(edge, cx)),
                )
                .into_any_element(),
        )
    }
}

//! The conversation panel's place in the window: the button that floats in the top right corner of a pane's screen, the
//! panel that lies over the right side of that screen, its left edge that can be dragged, and which session file belongs
//! to which pane.
//! The panel itself is `conversation_panel.rs`. See `docs/design.md`, "Conversation panel".
//!
//! The panel lies over the terminal instead of taking room from it: a narrower terminal would make the agent draw its
//! whole session anew. The last rows of the terminal stay free, because the agent's input box is there.
// TEST:conversation_area::tests (the width rules); the button, the drag and the focus are checked in a real window (docs/design.md, "Conversation panel")
use super::terminal_area::NoGhost;
use super::*;
use crate::backend::Handle;
use crate::conversation::{self, Block};
use crate::conversation_panel::{Ask, ConversationPanel, PanelEvent};
use crate::session_ask;
use crate::session_files::{self, Files, OnMachine};
use crate::split::DIVIDER;
use crate::turn_jump::{self, Goal};
use dogr_shell::live::Terminal;
use std::path::PathBuf;

/// The rows at the bottom of the pane's screen that the panel leaves free: the agent's input box with its status line.
const FREE_ROWS: f32 = 6.0;

/// The fewest rows the panel keeps in a low pane; it then covers a part of the input box.
const MIN_ROWS: f32 = 8.0;

/// The fewest columns of text the panel is given while the pane has the room.
const MIN_COLUMNS: f32 = 40.0;

/// The width of a cell of the terminal font, as a part of the text size.
const CELL_WIDTH: f32 = 0.6;

/// The height of a cell of the terminal font, as a part of the text size. Close enough to keep rows free; the exact cell
/// is only known to the terminal view.
const CELL_HEIGHT: f32 = 1.32;

/// The width in logical pixels of the strip over the panel's left edge that the pointer can grab.
const EDGE_GRAB: f32 = 8.0;

/// The side of the button in the corner of the screen, in pixels at 100 %.
const BUTTON_SIDE: f32 = 26.0;

/// The gap between the button and the top of the screen, in pixels at 100 %.
const BUTTON_TOP: f32 = 6.0;

/// The gap between the button and the right edge of the screen, in pixels at 100 %: the terminal's scroll bar is there
/// and must stay free to grab.
const BUTTON_RIGHT: f32 = 14.0;

/// How opaque the button's ground is until the pointer is on it: the text under it shows through a little.
const BUTTON_FILL: f32 = 0.8;

/// The panel of one pane while it is open.
pub(super) struct ConversationOpen {
    /// The panel.
    panel: Entity<ConversationPanel>,
    /// Carries what the panel asks of the window.
    _events: Subscription,
    /// Moves the pane's screen to a clicked question or answer; a new click ends the old way.
    _jump: Option<Task<()>>,
}

/// An edge of a panel while the pointer carries it.
#[derive(Clone)]
struct EdgeDrag {
    /// The pane whose panel it is.
    address: String,
    /// Which edge it is.
    edge: Edge,
}

/// The edges of a panel that can be dragged.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Edge {
    /// The left one: it sets the width.
    Left,
    /// The bottom one: it sets the height.
    Bottom,
}

/// How wide the panel is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
enum PanelWidth {
    /// This part of the pane's width.
    Part(f32),
    /// This many logical pixels: the part would leave too few columns.
    Least(f32),
    /// The whole pane, which is too narrow for anything else.
    Whole,
}

/// Chooses how wide the panel is drawn.
///
/// # Parameters
/// - `part`: the width the person chose, as a part of the pane's width.
/// - `pane`: the pane's width in logical pixels, 0 when it is not known yet.
/// - `font_size`: the terminal text size in points.
///
/// # Returns
/// The width.
// TEST:conversation_area::tests[a_panel_keeps_enough_columns]
fn panel_width(part: f32, pane: f32, font_size: f32) -> PanelWidth {
    let least = MIN_COLUMNS * CELL_WIDTH * font_size + 2.0 * PADDING;
    if pane <= 0.0 || part * pane >= least {
        PanelWidth::Part(part)
    } else if pane > least {
        PanelWidth::Least(least)
    } else {
        PanelWidth::Whole
    }
}

/// The question a panel asks again and again: which session its pane shows.
///
/// # Parameters
/// - `handle`: the pane's connection.
/// - `terminal`: the pane, as its backend addresses it.
/// - `files`: where the pane's session files are.
fn session_question(handle: Handle, terminal: Terminal, files: Files) -> Ask {
    Arc::new(move || session_ask::ask(&handle, &terminal, &files))
}

impl DogrApp {
    /// Where the sessions of a pane's agent are, and the folder they belong to.
    ///
    /// # Parameters
    /// - `address`: the pane.
    ///
    /// # Returns
    /// This computer's files, or the pane's machine when it can run programs for the window; `None` when the pane runs
    /// no agent whose sessions are known, has no folder, or is on a machine that cannot be asked (no `exec`, Windows).
    fn conversation_files(&self, address: &str) -> Option<(Files, PathBuf)> {
        let (machine, pane) = self.model.world.terminal(address)?;
        let facts = pane.facts();
        if !conversation::is_known(facts.agent) {
            return None;
        }
        if machine.is_on_this_computer() {
            let home = std::env::home_dir()?;
            let folder = dogr_term::links::folder_of(facts.cwd, Some(&home))?;
            return Some((Files::Here(home), folder));
        }
        let folder = facts.cwd.trim();
        if folder.is_empty() || session_files::is_windows_path(folder) {
            return None;
        }
        let folder = PathBuf::from(folder);
        let id = machine.id.clone();
        let handle = self.pane_handle(address)?;
        if !dogr_hc::exec::can_exec(handle.as_ref()) {
            return None;
        }
        let run = Arc::new(OnMachine::new(handle, id));
        Some((Files::there(run), folder))
    }

    /// The connection of a pane.
    ///
    /// # Parameters
    /// - `address`: the pane.
    fn pane_handle(&self, address: &str) -> Option<Handle> {
        let pane = identity::parse_pane_key(address)?;
        let (handle, _) = self.handles.terminal(&self.model.world, &pane)?;
        Some(handle)
    }

    /// The connection that can tell which session a pane shows, and the pane as its backend addresses it.
    ///
    /// # Parameters
    /// - `address`: the pane.
    ///
    /// # Returns
    /// A key that names the connection, and what [`session_question`] needs; `None` while no known agent runs in the pane,
    /// its connection is closed, or the backend cannot tell.
    fn session_source(&self, address: &str) -> Option<(usize, Handle, Terminal)> {
        let (_, pane) = self.model.world.terminal(address)?;
        if !conversation::is_known(pane.facts().agent) {
            return None;
        }
        let pane = identity::parse_pane_key(address)?;
        let (handle, terminal) = self.handles.terminal(&self.model.world, &pane)?;
        // The connection's own object names it: after a reconnect the question goes to the new one.
        let key = Arc::as_ptr(&handle).cast::<()>() as usize;
        session_ask::can_ask(handle.as_ref()).then_some((key, handle, terminal))
    }

    /// The button in the top right corner of a pane's screen that opens its conversation panel. It floats over the
    /// content; the open panel covers the corner and has its own close button.
    ///
    /// # Parameters
    /// - `address`: the pane.
    /// - `cx`: the view context (the hover hint and the click handler).
    ///
    /// # Returns
    /// The button; `None` when the pane has no conversation to show (see [`DogrApp::conversation_files`]) or the panel is
    /// open.
    pub(super) fn conversation_button(
        &self,
        address: &str,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        if self.conversations.contains_key(address) {
            return None;
        }
        self.conversation_files(address)?;
        let p = &self.palette;
        let id = format!("pane-conversation-{address}");
        let target = address.to_owned();
        Some(
            div()
                .id(SharedString::from(id.clone()))
                .absolute()
                .top(self.ui(BUTTON_TOP))
                .right(self.ui(BUTTON_RIGHT))
                .size(self.ui(BUTTON_SIDE))
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .border_1()
                .border_color(p.border)
                .bg(p.chrome.opacity(BUTTON_FILL))
                .text_color(p.muted)
                .hover(|s| s.bg(p.chrome).text_color(p.foreground))
                .cursor_pointer()
                // The terminal under the button must not take the press for a selection or a mouse report.
                .occlude()
                .tip(self, cx, id, t("desktop.conversation.title"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.open_conversation(&target, cx);
                }))
                .child(crate::icons::conversation_icon().size_4()),
        )
    }

    /// Opens the conversation panel of a pane.
    ///
    /// # Parameters
    /// - `address`: the pane.
    /// - `cx`: the view context.
    fn open_conversation(&mut self, address: &str, cx: &mut Context<Self>) {
        let Some((files, folder)) = self.conversation_files(address) else {
            return;
        };
        self.clear_hover(cx);
        let start = self.conversation_places.get(address).cloned();
        let source = self.session_source(address).map(|(key, handle, terminal)| {
            (key, session_question(handle, terminal, files.clone()))
        });
        let (palette, theme) = (self.palette.clone(), self.terminal_theme.clone());
        let font_size = self.settings.font_size;
        // The events are heard from the first one on: the panel is made before the subscription, but it sends its events
        // only when this turn is over.
        let panel = cx.new(|cx| {
            ConversationPanel::new(files, folder, start, source, palette, theme, font_size, cx)
        });
        let pane = address.to_owned();
        let events = cx.subscribe(&panel, move |this, _, event: &PanelEvent, cx| match event {
            PanelEvent::Close => this.close_conversation(&pane, cx),
            PanelEvent::Listed => {
                this.focus_pending = true;
                cx.notify();
            }
            PanelEvent::Copied => this.show_copied(&pane, cx),
            PanelEvent::Jump(blocks, at) => {
                this.jump_to_turn(&pane, Arc::clone(blocks), *at, cx);
            }
        });
        self.conversations.insert(
            address.to_owned(),
            ConversationOpen {
                panel,
                _events: events,
                _jump: None,
            },
        );
        cx.notify();
    }

    /// Moves the pane's own screen to a question or an answer of its panel. The panel stays open, and the keyboard goes
    /// back to the pane.
    ///
    /// # Parameters
    /// - `address`: the pane.
    /// - `blocks`: the conversation as the panel shows it.
    /// - `at`: the clicked block's place in it.
    /// - `cx`: the view context.
    // TEST:turn_jump::tests (the rules); checked in a real window (docs/design.md, "Conversation panel")
    fn jump_to_turn(
        &mut self,
        address: &str,
        blocks: Arc<Vec<Block>>,
        at: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self.panes.get(address).map(|pane| pane.view.downgrade()) else {
            return;
        };
        let pane = address.to_owned();
        let jump = cx.spawn(async move |this, cx| {
            let goal = cx
                .background_executor()
                .spawn(async move { Goal::of(&blocks, at) })
                .await;
            let reached = match goal {
                Some(goal) => turn_jump::reach(&view, &goal, cx).await,
                None => false,
            };
            if !reached {
                let _ = this.update(cx, |app, cx| {
                    let hold = terminal_area::REFUSED_SHOW;
                    app.show_note(&pane, "desktop.conversation.notFound", hold, cx);
                });
            }
        });
        if let Some(open) = self.conversations.get_mut(address) {
            open._jump = Some(jump);
        }
        self.focus_pending = true;
        cx.notify();
    }

    /// Closes the conversation panel of a pane and gives the keyboard back to the chosen terminal. Where it was scrolled to
    /// is kept for the next panel of the pane.
    ///
    /// # Parameters
    /// - `address`: the pane.
    /// - `cx`: the view context.
    fn close_conversation(&mut self, address: &str, cx: &mut Context<Self>) {
        if let Some(open) = self.conversations.remove(address) {
            match open.panel.read(cx).place(cx) {
                Some(place) => self.conversation_places.insert(address.to_owned(), place),
                None => self.conversation_places.remove(address),
            };
            self.clear_hover(cx);
            self.focus_pending = true;
            cx.notify();
        }
    }

    /// Keeps the open panels in step with their panes: whether the agent works, and which panes are gone. Writes the
    /// width once its drag is over. Called every frame, and does nothing when no panel was ever opened.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    pub(super) fn sync_conversations(&mut self, cx: &mut Context<Self>) {
        if self.conversation_dragged && !cx.has_active_drag() {
            self.conversation_dragged = false;
            self.save_settings();
        }
        if self.conversations.is_empty() && self.conversation_places.is_empty() {
            return;
        }
        let alive: HashSet<String> = self
            .model
            .pane_keys()
            .into_iter()
            .chain(self.panes.keys().cloned())
            .collect();
        self.conversations
            .retain(|address, _| alive.contains(address));
        self.conversation_places
            .retain(|address, _| alive.contains(address));
        for (address, open) in &self.conversations {
            let working = self
                .model
                .world
                .terminal(address)
                .is_some_and(|(_, pane)| pane.facts().status == AgentStatus::Working);
            let source = self.session_source(address);
            let handle = self.pane_handle(address);
            open.panel.update(cx, |panel, cx| {
                panel.set_working(working, cx);
                if let Some(handle) = handle {
                    panel.renew(handle);
                }
                let files = panel.files().clone();
                panel.set_source(
                    source.as_ref().map(|(key, ..)| *key),
                    || {
                        let (_, handle, terminal) =
                            source.expect("a key is made only from a found source");
                        session_question(handle, terminal, files)
                    },
                    cx,
                );
            });
        }
    }

    /// Gives the open panels the window's colours after a change of theme.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    pub(super) fn theme_conversations(&self, cx: &mut Context<Self>) {
        for open in self.conversations.values() {
            let (palette, theme) = (self.palette.clone(), self.terminal_theme.clone());
            open.panel
                .update(cx, |panel, cx| panel.set_theme(palette, theme, cx));
        }
    }

    /// Gives the open panels the terminal text size after a change.
    ///
    /// # Parameters
    /// - `size`: points.
    /// - `cx`: the view context.
    pub(super) fn size_conversations(&self, size: f32, cx: &mut Context<Self>) {
        for open in self.conversations.values() {
            open.panel
                .update(cx, |panel, cx| panel.set_font_size(size, cx));
        }
    }

    /// The conversation panel of a pane, laid over the right side of its screen.
    ///
    /// # Parameters
    /// - `address`: the pane.
    /// - `cx`: the view context (the drag and the click handlers).
    ///
    /// # Returns
    /// A box over the whole screen; a click in it beside the panel closes the panel and goes on to the terminal. `None`
    /// when the panel is closed.
    pub(super) fn conversation_view(
        &self,
        address: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.conversations.get(address)?;
        let p = &self.palette;
        let font_size = self.settings.font_size;
        let row = CELL_HEIGHT * font_size;
        // The pane's line is as wide as its screen; the last frame noted where it was drawn.
        let pane_width = self
            .anchors
            .borrow()
            .get(&format!("pane-head:{address}"))
            .map_or(0.0, |line| f32::from(line.size.width));
        let width = panel_width(self.settings.conversation_width, pane_width, font_size);
        let (chosen, dragged) = (address.to_owned(), address.to_owned());
        let left = address.to_owned();
        // A strip lies inside the panel's left and bottom edge, so it never takes a click meant for the terminal beside
        // it. A line in the accent colour shows that it can be dragged.
        let strip = |edge: Edge| {
            let group = SharedString::from(match edge {
                Edge::Left => format!("conversation-edge-{address}"),
                Edge::Bottom => format!("conversation-bottom-{address}"),
            });
            let line = div()
                .absolute()
                .left_0()
                .group_hover(group.clone(), |s| s.bg(p.accent));
            let line = match edge {
                Edge::Left => line.top_0().h_full().w(px(DIVIDER)),
                Edge::Bottom => line.bottom_0().w_full().h(px(DIVIDER)),
            };
            let strip = div()
                .id(group.clone())
                .group(group)
                .absolute()
                .left_0()
                // The press must not reach the text under the strip, or the drag would select it.
                .occlude()
                .on_drag(
                    EdgeDrag {
                        address: address.to_owned(),
                        edge,
                    },
                    |_, _, _, cx| cx.new(|_| NoGhost),
                )
                .child(line);
            match edge {
                Edge::Left => strip.top_0().h_full().w(px(EDGE_GRAB)).cursor_col_resize(),
                Edge::Bottom => strip
                    .bottom_0()
                    .w_full()
                    .h(px(EDGE_GRAB))
                    .cursor_row_resize(),
            }
        };
        let panel = div()
            .id(SharedString::from(format!("conversation-{address}")))
            .absolute()
            .top_0()
            .right_0()
            .min_h(px(MIN_ROWS * row))
            .occlude()
            .shadow_lg()
            // The panel keeps the press from the pane's own box, so it chooses the pane itself.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                    if this.float_kind_of(&chosen) != Some(float_area::FloatKind::Quick)
                        && this.model.selection.pane.as_deref() != Some(chosen.as_str())
                    {
                        this.model.select_pane(&chosen);
                        cx.notify();
                    }
                }),
            )
            .child(open.panel.clone())
            .child(strip(Edge::Left))
            .child(strip(Edge::Bottom));
        // Until the person drags the bottom edge, the last rows stay free for the agent's input box.
        let panel = match self.settings.conversation_height {
            Some(part) => panel.h(relative(part)),
            None => panel.bottom(px(FREE_ROWS * row)),
        };
        let panel = match width {
            PanelWidth::Part(part) => panel.w(relative(part)),
            PanelWidth::Least(least) => panel.w(px(least)),
            PanelWidth::Whole => panel.w_full(),
        };
        Some(
            div()
                .absolute()
                .inset_0()
                // The panel occludes this box, so only a press beside it comes here. It is not kept from the terminal: the
                // click still starts a selection or reaches the program.
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                        this.close_conversation(&left, cx);
                    }),
                )
                .on_drag_move(
                    cx.listener(move |this, event: &DragMoveEvent<EdgeDrag>, _, cx| {
                        // Every open panel hears every edge drag: only the one the edge belongs to answers.
                        let drag = event.drag(cx);
                        if drag.address == dragged {
                            let edge = drag.edge;
                            this.drag_conversation(edge, event.event.position, event.bounds, cx);
                        }
                    }),
                )
                .child(panel)
                .into_any_element(),
        )
    }

    /// Follows the pointer with an edge of the panel. Width and height are each one setting for every panel.
    ///
    /// # Parameters
    /// - `edge`: the edge the pointer carries.
    /// - `at`: where the pointer is, in window coordinates.
    /// - `pane`: the bounds of the pane's screen.
    /// - `cx`: the view context.
    fn drag_conversation(
        &mut self,
        edge: Edge,
        at: Point<Pixels>,
        pane: Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if pane.size.width <= px(0.0) || pane.size.height <= px(0.0) {
            return;
        }
        let changed = match edge {
            Edge::Left => {
                let part =
                    settings::clamp_conversation_width((pane.right() - at.x) / pane.size.width);
                let old = std::mem::replace(&mut self.settings.conversation_width, part);
                (part - old).abs() > f32::EPSILON
            }
            Edge::Bottom => {
                let part = ((at.y - pane.top()) / pane.size.height)
                    .clamp(settings::MIN_CONVERSATION_HEIGHT, 1.0);
                self.settings.conversation_height.replace(part) != Some(part)
            }
        };
        if changed {
            // Written once the drag is over (see `sync_conversations`), not at every step of the pointer.
            self.conversation_dragged = true;
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: the toolkit's glob import would put its own `test` attribute in place of the standard one.
    use super::{PanelWidth, panel_width};

    #[test]
    fn a_panel_keeps_enough_columns() {
        // 40 columns of 14 point text and the padding: 352 pixels.
        assert_eq!(panel_width(0.5, 1000.0, 14.0), PanelWidth::Part(0.5));
        assert!(matches!(
            panel_width(0.45, 600.0, 14.0),
            PanelWidth::Least(least) if (least - 352.0).abs() < 0.1
        ));
        assert_eq!(panel_width(0.45, 300.0, 14.0), PanelWidth::Whole);
        // The pane has not been drawn yet: the chosen part is right in most panes.
        assert_eq!(panel_width(0.45, 0.0, 14.0), PanelWidth::Part(0.45));
    }
}

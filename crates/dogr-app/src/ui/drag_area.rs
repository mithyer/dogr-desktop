//! Press-and-drag reordering of the workspace cards (step G7 of `docs/design.md`).
//!
//! A first-level card, a worktree card inside a card, and a tab group (carried by any of its pane rows) can be picked up
//! with the mouse and dropped next to a neighbour of the same list. A thin accent line in the neighbour shows where the
//! item will land; the new order is saved in Dogr's own storage only. The rules (what lands where, the new order) are the
//! pure module [`crate::reorder`]; this file is the engine's drag and drop wiring. It is a child module of `ui` so that
//! it can reach the private fields of [`DogrApp`].
// TEST:reorder::tests (the rules); the pointer handling is checked in a window (see docs/design.md, "As built in G7")
use super::*;
use crate::reorder::{self, Carried, Container, Over};

/// One place in a list of cards: what an element needs to be picked up and to take a drop.
#[derive(Clone)]
pub(super) struct Slot {
    /// The machine's key in the store.
    pub(super) machine: String,
    /// The list the element is in.
    pub(super) container: Container,
    /// The element's key in that list.
    pub(super) key: String,
    /// The keys of the whole list in the order they are drawn now.
    pub(super) siblings: Rc<Vec<String>>,
    /// The text of the small picture that follows the pointer.
    pub(super) label: String,
}

/// The small picture that follows the pointer while something is carried.
struct DragGhost {
    /// What it says.
    label: SharedString,
    /// The colours it is drawn with (from the theme, copied when the drag starts).
    palette: Palette,
}

impl Render for DragGhost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(self.palette.accent)
            .bg(self.palette.popover)
            .text_color(self.palette.foreground)
            .text_sm()
            .child(self.label.clone())
    }
}

impl DogrApp {
    /// Makes an element something that can be picked up (the engine starts the drag after a few pixels of movement; a
    /// press that does not move stays a click).
    ///
    /// # Parameters
    /// - `element`: the element that is pressed.
    /// - `slot`: what it carries.
    pub(super) fn reorder_source(&self, element: Stateful<Div>, slot: &Slot) -> Stateful<Div> {
        let carried = Carried {
            machine: slot.machine.clone(),
            container: slot.container.clone(),
            key: slot.key.clone(),
            label: slot.label.clone(),
        };
        let palette = self.palette.clone();
        element.on_drag(carried, move |carried, _offset, _window, cx| {
            let ghost = DragGhost {
                label: SharedString::from(carried.label.clone()),
                palette: palette.clone(),
            };
            cx.new(|_| ghost)
        })
    }

    /// Makes an element take drops of its own list: while something is carried it tells where the item would land, draws
    /// the line there, and on release saves the new order.
    ///
    /// # Parameters
    /// - `element`: the neighbour that something can land next to.
    /// - `slot`: the neighbour's place in its list.
    /// - `cx`: the view context.
    pub(super) fn reorder_target(
        &self,
        element: Stateful<Div>,
        slot: &Slot,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = &self.palette;
        // The line is drawn only while a drag is on; a state left over from an earlier drag shows nothing.
        let mut element = element.relative();
        if let Some(over) = self
            .reorder_over
            .as_ref()
            .filter(|o| cx.has_active_drag() && o.container == slot.container && o.key == slot.key)
        {
            let bar = div().absolute().left_0().right_0().h(px(2.0)).bg(p.accent);
            element = element.child(if over.after {
                bar.bottom_0()
            } else {
                bar.top_0()
            });
        }
        let (machine, container, key, siblings) = (
            slot.machine.clone(),
            slot.container.clone(),
            slot.key.clone(),
            Rc::clone(&slot.siblings),
        );
        let (move_machine, move_container, move_key, move_siblings) = (
            machine.clone(),
            container.clone(),
            key.clone(),
            Rc::clone(&siblings),
        );
        element
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<Carried>, _window, cx| {
                    // Every element with this listener hears every move of the drag: only the one under the pointer, in
                    // the carried item's own list, answers.
                    let carried = event.drag(cx).clone();
                    let position = event.event.position;
                    let bounds = event.bounds;
                    let mine =
                        |over: &Over| over.container == move_container && over.key == move_key;
                    let after = reorder::after_middle(
                        f32::from(position.y),
                        f32::from(bounds.origin.y),
                        f32::from(bounds.size.height),
                    );
                    let lands = bounds.contains(&position)
                        && reorder::may_land(&carried, &move_machine, &move_container)
                        && reorder::moved(&move_siblings, &carried.key, &move_key, after).is_some();
                    let next = if lands {
                        Some(Over {
                            container: move_container.clone(),
                            key: move_key.clone(),
                            after,
                        })
                    } else if this.reorder_over.as_ref().is_some_and(mine) {
                        // The pointer left this neighbour: take back only what this one had set.
                        None
                    } else {
                        return;
                    };
                    if this.reorder_over != next {
                        this.reorder_over = next;
                        cx.notify();
                    }
                }),
            )
            .on_drop(cx.listener(move |this, carried: &Carried, _window, cx| {
                // Every ancestor hears the drop too; only the neighbour that showed the line acts.
                let Some(over) = this.reorder_over.clone() else {
                    return;
                };
                if over.container != container
                    || over.key != key
                    || !reorder::may_land(carried, &machine, &container)
                {
                    return;
                }
                this.reorder_over = None;
                if let Some(order) = reorder::moved(&siblings, &carried.key, &key, over.after) {
                    reorder::save(
                        &mut this.store,
                        &machine,
                        &container,
                        order,
                        store::now_secs(),
                    );
                    this.flush_store();
                }
                cx.notify();
            }))
    }
}

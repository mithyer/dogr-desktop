//! The "Commands" page of the search panel: it draws the list of commands and does what the chosen one says. Which
//! commands exist, which work now and in which order the typed words put them is plain data in [`crate::commands`].
use super::search_area::{Page, SearchPanel};
use super::*;
use crate::commands::{self, Command, Facts, Group};

/// The height of one row of the command list at a UI scale of 100 %.
pub(super) const COMMAND_ROW_HEIGHT: f32 = 36.0;

impl DogrApp {
    /// The machines a new workspace can be made on from the commands page: the same ones the plus of the workspaces
    /// header offers (the machines of the chosen merged group that answer, else the chosen machine when it answers), so
    /// the page never offers a machine picker that the header would not open.
    ///
    /// # Returns
    /// The machines' keys; empty when none can be reached (the command is then not offered).
    fn command_machines(&self) -> Vec<String> {
        match self.merged_group() {
            Some(group) => group
                .machines
                .iter()
                .filter_map(|key| self.model.machine(key))
                .filter(|machine| machine.connected())
                .map(|machine| machine_key(machine).to_owned())
                .collect(),
            None => self
                .model
                .selected_machine()
                .filter(|machine| machine.connected())
                .map(|machine| machine_key(machine).to_owned())
                .into_iter()
                .collect(),
        }
    }

    /// What the commands page needs to know about the window to say which commands work now.
    ///
    /// # Returns
    /// The facts.
    fn command_facts(&self) -> Facts {
        Facts {
            folded: self.folded,
            only_needs: self.only_needs,
            panes: self.pane_actions(),
            can_find: self.find_target().is_some(),
            can_make_space: !self.command_machines().is_empty(),
        }
    }

    /// Makes the list of the commands page again (what works now and the names in the person's language) and ranks it
    /// for the words in the field. Called each time the page shows.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    // TEST: none; checked in a real window (docs/design.md, "The search panel")
    pub(super) fn commands_enter(&mut self, cx: &mut Context<Self>) {
        let rows = commands::available(&self.command_facts());
        let titles: Vec<String> = rows
            .iter()
            .map(|row| t(row.title_key).to_string())
            .collect();
        // The pane the pane commands of this list are for.
        let pane = self.find_target();
        if let Some(panel) = self.search.as_mut() {
            panel.commands = rows;
            panel.command_titles = titles;
            panel.command_pane = pane;
        }
        self.commands_refresh(cx);
    }

    /// Ranks the commands again for the words in the field and puts the cursor on the best one.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    pub(super) fn commands_refresh(&mut self, cx: &mut Context<Self>) {
        let groups: Vec<String> = Group::ALL
            .iter()
            .map(|group| t(group.label_key()).to_string())
            .collect();
        let Some(panel) = self.search.as_mut() else {
            return;
        };
        let text = panel.input.read(cx).value();
        panel.command_hits = commands::rank(
            &panel.commands,
            &panel.command_titles,
            &groups,
            &text,
            &self.recent_commands,
        );
        panel.cursor = 0;
        panel.top = 0;
        cx.notify();
    }

    /// Runs the command on a row of the list. Most commands close the panel first and give the keyboard back to the
    /// terminal (a command that opens a pop window leaves the keyboard to it); the find command only changes the page.
    ///
    /// # Parameters
    /// - `at`: the row (an index into the hits of the page).
    /// - `window`: the window (the pop windows open next to a button).
    /// - `cx`: the view context.
    // TEST: none; checked in a real window (docs/design.md, "The search panel")
    pub(super) fn run_command(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let command = self
            .search
            .as_ref()
            .and_then(|panel| {
                let hit = panel.command_hits.get(at)?;
                panel.commands.get(hit.index)
            })
            .map(|row| row.command);
        let Some(command) = command else {
            return;
        };
        // The list was made when the page showed; the window may have changed since (a pane closed, columns folded). A
        // row that no longer fits is not run: the list is made again instead, so that the person sees what works now.
        let listed_pane = self
            .search
            .as_ref()
            .and_then(|panel| panel.command_pane.clone());
        let now = commands::available(&self.command_facts());
        if !commands::still_works(
            command,
            listed_pane.as_deref(),
            self.find_target().as_deref(),
            &now,
        ) {
            self.commands_enter(cx);
            return;
        }
        commands::remember(&mut self.recent_commands, command);
        if command == Command::Find {
            // The same panel, on the page that searches the terminal that has the keyboard.
            self.search_show(Page::Find, window, cx);
            return;
        }
        // The terminal must not take the keyboard back in this frame if a command opens a pop window; the focus rule in
        // `render` waits while one is open.
        self.search = None;
        self.focus_pending = true;
        match command {
            Command::Settings => {
                let anchor = self.trigger(GEAR_KEY, window);
                self.open_settings(anchor, window, cx);
            }
            Command::CheckUpdates => {
                self.check_for_update(true, cx);
                // The answer is in the settings, under "Updates".
                let anchor = self.trigger(GEAR_KEY, window);
                self.open_settings(anchor, window, cx);
            }
            Command::TextLarger => {
                self.set_font_size(self.settings.font_size + 1.0, cx);
                self.refresh_settings(window, cx);
            }
            Command::TextSmaller => {
                self.set_font_size(self.settings.font_size - 1.0, cx);
                self.refresh_settings(window, cx);
            }
            Command::TextReset => {
                self.set_font_size(settings::DEFAULT_FONT_SIZE, cx);
                self.refresh_settings(window, cx);
            }
            Command::FoldColumn => self.fold_columns(true, cx),
            Command::UnfoldColumn => self.fold_columns(false, cx),
            Command::ToggleNeeds => self.only_needs = !self.only_needs,
            Command::NewSpace => {
                let usable = self.command_machines();
                let anchor = self.trigger(super::spaces_area::NEW_SPACE_KEY, window);
                self.start_new_space(&usable, anchor, window, cx);
            }
            Command::Pane(action) => self.run_pane_action(action, cx),
            // Handled above.
            Command::Find => {}
        }
        cx.notify();
    }

    /// The list of the commands page: the rows that show, or the words that say nothing matched.
    ///
    /// # Parameters
    /// - `cx`: the view context (the click handlers).
    ///
    /// # Returns
    /// The list.
    pub(super) fn commands_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.palette;
        let Some(panel) = self.search.as_ref() else {
            return div().into_any_element();
        };
        if panel.command_hits.is_empty() {
            return div()
                .p_4()
                .text_color(p.muted)
                .child(t("desktop.search.none"))
                .into_any_element();
        }
        v_flex()
            .children(
                panel
                    .command_hits
                    .iter()
                    .enumerate()
                    .skip(panel.top)
                    .take(self.visible_rows())
                    .filter_map(|(at, hit)| {
                        self.command_row(panel, hit, at, at == panel.cursor, cx)
                    }),
            )
            .into_any_element()
    }

    /// One row of the command list: the name with the letters that matched in the accent colour, the shortcut that does
    /// the same when there is one, and the group.
    ///
    /// # Parameters
    /// - `panel`: the open panel (the rows and their names).
    /// - `hit`: how the command matched.
    /// - `at`: the row's place in the list (what a click runs).
    /// - `selected`: whether the cursor is on it.
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// The row, or `None` when the hit has no command (the list changed under it).
    fn command_row(
        &self,
        panel: &SearchPanel,
        hit: &commands::Hit,
        at: usize,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let p = &self.palette;
        let row = panel.commands.get(hit.index)?;
        let title = panel.command_titles.get(hit.index)?.clone();
        // The letters of the name that matched, in the accent colour and bold.
        let letters: Vec<(usize, char)> = title.char_indices().collect();
        let mut marked: Vec<(std::ops::Range<usize>, HighlightStyle)> = Vec::new();
        for &place in &hit.marks {
            if let Some(&(start, letter)) = letters.get(place) {
                marked.push((
                    start..start + letter.len_utf8(),
                    HighlightStyle {
                        color: Some(p.accent),
                        font_weight: Some(FontWeight::BOLD),
                        ..Default::default()
                    },
                ));
            }
        }
        let name = StyledText::new(title).with_highlights(marked);
        let caps = commands::shortcut(row.command, cfg!(target_os = "macos"));
        let line = h_flex()
            .id(SharedString::from(format!("command-{at}")))
            .h(self.ui(COMMAND_ROW_HEIGHT))
            .px_3()
            .gap_2()
            .items_center()
            .cursor_pointer();
        // The row under the cursor is drawn as chosen.
        let line = if selected { line.bg(p.selected) } else { line };
        Some(
            line.hover(|line| line.bg(p.hover))
                .on_click(cx.listener(move |this, _, window, cx| this.run_command(at, window, cx)))
                .child(div().flex_1().min_w_0().truncate().child(name))
                .children(
                    caps.map(|caps| div().flex_none().text_xs().text_color(p.dim).child(caps)),
                )
                .child(
                    div()
                        .flex_none()
                        .px_1p5()
                        .rounded_sm()
                        .border_1()
                        .border_color(p.border)
                        .text_xs()
                        .text_color(p.muted)
                        .child(t(row.group.label_key())),
                )
                .into_any_element(),
        )
    }
}

//! The preview of a picture that was clicked in a terminal: the real picture, as big as the window allows (but at
//! most twice its own size), in the middle of the whole window on a veil.
//!
//! A click on a picture drawn by a program that does not track the mouse makes the terminal view say so
//! (`dogr_term::view::PictureClicked`). The preview first shows the picture as it is on the screen, and swaps it for
//! the real one as soon as that is loaded: a picture kept on disk is read and decoded on a background thread and
//! scaled to the size it is shown at (never bigger than the picture itself), so the preview costs about the size of
//! the window and no more, and it is freed when the preview closes.
//!
//! A click anywhere, or Esc, closes it. While it is open it holds the keyboard (that is why Esc does not reach the
//! program in the terminal) and takes every click and wheel turn, so nothing happens in the panes below.

use super::*;
use dogr_term::images::{PREVIEW_MARGIN, preview_fit, render_image};

actions!(
    preview,
    [
        /// Closes the preview of a picture.
        ClosePreview
    ]
);

/// Key context of the preview: the Esc binding only works while the preview has the keyboard.
const CONTEXT: &str = "PicturePreview";

/// How much of the page colour covers the window behind a preview (the screen stays faintly readable).
const VEIL: f32 = 0.7;

/// Binds Esc for the preview. Called once at start.
///
/// # Parameters
/// - `cx`: the application.
pub(super) fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", ClosePreview, Some(CONTEXT))]);
}

/// A picture of a terminal shown big over the window after a click on it.
pub(super) struct Preview {
    /// The pane whose picture it is: the preview ends when that pane is no longer on screen. `None` for a picture that
    /// belongs to no pane (an attachment of the clipboard panel).
    pub(super) address: Option<String>,
    /// The picture as it is on the screen (cropped to what shows there): shown until the real one is loaded.
    first: Arc<RenderImage>,
    /// Whether `first` was made for the preview alone (a clipboard picture), so it is dropped from the window's atlas when
    /// the preview closes; a terminal's picture stays with its terminal.
    owned: bool,
    /// The real picture at the size of the preview, once it is loaded.
    sharp: Option<Arc<RenderImage>>,
    /// The real picture's own size in pixels (it gives the shape and the size limit of the preview).
    original: (u32, u32),
    /// The loading of the real picture; dropping the preview cancels it.
    _load: Task<()>,
}

impl DogrApp {
    /// Shows a picture the person clicked in a terminal, big, in the middle of the window, and starts loading the real
    /// picture at the size it is shown at.
    ///
    /// # Parameters
    /// - `address`: the pane whose terminal was clicked.
    /// - `clicked`: the picture as drawn, the real picture and the screen's scale.
    /// - `cx`: the view context.
    // TEST:images::tests[the_preview_fills_the_window_but_a_small_picture_is_enlarged_only_twice, a_clicked_picture_is_loaded_whole_at_the_size_asked_for]
    pub(super) fn show_preview(
        &mut self,
        address: &str,
        clicked: &PictureClicked,
        cx: &mut Context<Self>,
    ) {
        self.close_preview_now();
        let original = clicked.whole.size();
        // What to decode: the size the preview will have, in device pixels (the picture is never made bigger).
        let shown = preview_fit(original, clicked.scale, self.viewport, PREVIEW_MARGIN);
        let device = (
            (f32::from(shown.width) * clicked.scale).round().max(1.0) as u32,
            (f32::from(shown.height) * clicked.scale).round().max(1.0) as u32,
        );
        let whole = clicked.whole.clone();
        let load = cx.spawn(async move |app, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move { whole.load(device) })
                .await;
            // A picture that cannot be read any more (the file went with its scrollback) keeps the screen's copy.
            let Some(sharp) = loaded.ok().and_then(render_image) else {
                return;
            };
            let _ = app.update(cx, |app, cx| {
                if let Some(preview) = app.preview.as_mut() {
                    preview.sharp = Some(sharp);
                    cx.notify();
                }
            });
        });
        self.preview = Some(Preview {
            address: Some(address.to_owned()),
            first: clicked.image.clone(),
            owned: false,
            sharp: None,
            original,
            _load: load,
        });
        self.preview_focus_pending = true;
        cx.notify();
    }

    /// Shows a picture file big (an attachment of the clipboard panel): it is decoded on a background thread at the size
    /// of the window and shown once it is ready. A file that is not a picture shows nothing.
    ///
    /// # Parameters
    /// - `bytes`: the file.
    /// - `window`: the window (its size and scale decide the size the picture is decoded at).
    /// - `cx`: the view context.
    // TEST:read_pictures::tests[a_picture_file_becomes_a_small_copy] (the decoding); checked in a real window (docs/design.md, "Clipboard")
    pub(super) fn show_picture_bytes(
        &mut self,
        bytes: Vec<u8>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let scale = window.scale_factor();
        let viewport = window.viewport_size();
        // The device pixels of the whole window: the preview is never bigger, and the picture is never made bigger.
        let fit = (
            (f32::from(viewport.width) * scale).round().max(1.0) as u32,
            (f32::from(viewport.height) * scale).round().max(1.0) as u32,
        );
        cx.spawn(async move |app, cx| {
            let decoded = cx
                .background_executor()
                .spawn(async move { dogr_term::read_pictures::decode_fitted(&bytes, fit) })
                .await;
            let Ok((decoded, original)) = decoded else {
                return;
            };
            let Some(image) = render_image(decoded) else {
                return;
            };
            let _ = app.update(cx, |app, cx| {
                app.close_preview_now();
                app.preview = Some(Preview {
                    address: None,
                    first: image,
                    owned: true,
                    sharp: None,
                    original,
                    _load: Task::ready(()),
                });
                app.preview_focus_pending = true;
                cx.notify();
            });
        })
        .detach();
    }

    /// Ends the preview and hands its picture over for dropping from the window's atlas (done at the next frame).
    pub(super) fn close_preview_now(&mut self) {
        if let Some(preview) = self.preview.take() {
            let from_clipboard = preview.address.is_none() && self.clip.is_some();
            self.preview_gone.extend(preview.sharp);
            if preview.owned {
                self.preview_gone.push(preview.first);
            }
            // A preview opened from a clipboard attachment returns focus to the clipboard; a terminal preview returns
            // it to the chosen terminal.
            if from_clipboard {
                self.clip_focus_pending = true;
            } else {
                self.focus_pending = true;
            }
        }
    }

    /// A click on the preview: it ends.
    fn click_preview(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        // The click was for the preview, not for the pane under it.
        cx.stop_propagation();
        self.close_preview_now();
        cx.notify();
    }

    /// Ends the preview of a pane that is no longer on screen (closed, or its tab was left), so it does not come back
    /// when the pane is shown again.
    pub(super) fn settle_preview(&mut self) {
        if let Some(preview) = &self.preview
            && let Some(address) = &preview.address
            && !self.shown_panes().contains(address)
        {
            self.close_preview_now();
        }
    }

    /// The preview over the whole window, if one is open.
    ///
    /// Also frees the pictures of previews that closed (the window keeps an uploaded picture until it is told).
    ///
    /// # Parameters
    /// - `window`: the window (its size decides the size of the preview).
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// The layer to draw over everything but the pop windows, or `None`.
    pub(super) fn preview_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        for gone in self.preview_gone.drain(..) {
            cx.drop_image(gone, Some(window));
        }
        // The preview takes the keyboard when it opens, so Esc is its own and not the program's.
        if self.preview.is_some() && std::mem::take(&mut self.preview_focus_pending) {
            window.focus(&self.preview_focus, cx);
        }
        let preview = self.preview.as_ref()?;
        let p = &self.palette;
        let fit = preview_fit(
            preview.original,
            window.scale_factor(),
            window.viewport_size(),
            PREVIEW_MARGIN,
        );
        let shown = preview
            .sharp
            .clone()
            .unwrap_or_else(|| preview.first.clone());
        Some(
            div()
                .id("picture-preview")
                .track_focus(&self.preview_focus)
                .key_context(CONTEXT)
                .on_action(cx.listener(|this, _: &ClosePreview, _, cx| {
                    this.close_preview_now();
                    cx.notify();
                }))
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .occlude()
                .overflow_hidden()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .bg(p.background.opacity(VEIL))
                .on_mouse_down(MouseButton::Left, cx.listener(Self::click_preview))
                .on_mouse_down(MouseButton::Right, cx.listener(Self::click_preview))
                .child(
                    div()
                        .border_1()
                        .border_color(p.border)
                        .bg(p.background)
                        .child(
                            // The shape of the real picture; the screen's copy may be cut or stretched to a cell box,
                            // so it is fitted inside instead of filling.
                            img(shown)
                                .object_fit(ObjectFit::Contain)
                                .w(fit.width)
                                .h(fit.height),
                        ),
                )
                .into_any_element(),
        )
    }
}

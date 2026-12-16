//! The Select tool's commands: copy, cut, paste, duplicate, delete and recolour what it holds. A
//! copy goes onto the system clipboard as JSON in a format of our own, so another PDF tab, in this
//! window or another, pastes it, beside a PNG and an SVG of it and the typed texts it holds as
//! plain text for other applications. A picture or text another application copied pastes too.

use std::rc::Rc;

use accent_core::pdf::{Clip, InkStyle, Matrix, Typed, then, typeable};
use adw::prelude::*;
use gtk::{gdk, glib};

use super::copied::{Copied, PNG};
use super::pictures::Incoming;
use super::protocol::{Clipping, Request, fresh_id};
use super::tab::PdfTab;
use super::tools::{Kind, Picked, clamp_move, clamp_onto};
use crate::clipboard::read;

/// What the clipboard calls strokes and texts copied off a PDF: a JSON list of [`Clip`]s.
pub const MIME: &str = "application/x-accent-pdf-ink";

/// What another application's JPEG is on the clipboard, which goes into the file as it is.
const JPEG: &str = "image/jpeg";

/// How far a paste in place, or a duplicate, lands down and right of what it copies, in page
/// points: and each picture of a drop of several from the one before.
pub(super) const STEP: f32 = 10.0;

impl PdfTab {
    /// Copy what the Select tool holds, or else the selected text: `Ctrl+C` and Copy Selection.
    pub fn copy(&self) {
        match self.view.picked() {
            Some((page, ids)) => self.clip(page, ids, Clipping::Copy),
            None => self.copy_selection(),
        }
    }

    /// Copy what the Select tool holds and take it off the page, as one step.
    pub fn cut(&self) {
        if let Some((page, ids)) = self.view.drop_picked() {
            self.clip(page, ids, Clipping::Cut);
        }
    }

    /// Hold every stroke, text and picture of ours on the page being read: Select All, which
    /// another editor's strokes stay out of, once the page's lists are `listed` (a tool in hand).
    pub fn select_all(&self, listed: bool) {
        self.view.pick_all(self.current_page(), listed);
    }

    /// What the Select tool holds pasted again a step down and right, as one step, the clipboard
    /// left alone: the copies are held after it, so another Duplicate steps on from them.
    pub fn duplicate(&self) {
        if let Some((page, ids)) = self.view.picked() {
            self.duplicate_by(page, ids, (STEP, STEP));
        }
    }

    /// The strokes, texts and pictures `ids` of `page` pasted again `by` points across and down,
    /// as one step, the copies held: what a Ctrl+drag of what Select holds drops.
    pub(super) fn duplicate_by(&self, page: usize, ids: Vec<u32>, by: (f32, f32)) {
        self.clip(page, ids, Clipping::Duplicate(by));
    }

    /// Take what the Select tool holds off the page, as one step.
    pub fn delete_picked(&self) {
        if let Some((page, ids)) = self.view.drop_picked() {
            self.ask(Request::Delete { page, ids });
        }
    }

    /// Give what the Select tool holds a swatch's colour, `None` being the accent, as one step:
    /// what the ring's Colour dots do. The file keeps the swatch's own colour, the accent as it is
    /// now, which the page's recolouring then shows as it shows the pen's ink.
    pub fn recolour_picked(&self, colour: Option<[u8; 3]>) {
        let rgb = colour.unwrap_or_else(crate::theme::accent_rgb);
        if let Some((page, ids)) = self.view.recolour_picked(rgb) {
            self.ask(Request::Recolour { page, ids, rgb });
        }
    }

    /// Recolour what the Select tool holds with the ring's swatch `i`, as clicking it does:
    /// Recolour Selection.
    pub fn recolour_swatch(&self, i: usize) {
        self.ring.recolour(i);
    }

    /// Whether the Select tool holds something a recolour reaches, which is what offers Recolour
    /// Selection.
    pub fn recolourable(&self) -> bool {
        !self.view.picked_colours().is_empty()
    }

    /// Ask the render thread for the strokes and texts `ids` of `page`, for `how`.
    fn clip(&self, page: usize, ids: Vec<u32>, how: Clipping) {
        if !matches!(how, Clipping::Duplicate(_)) {
            self.copying.set(self.copying.get() + 1);
        }
        self.ask(Request::Clip { page, ids, how });
    }

    /// Whether there is something to paste: drawings on the clipboard or on their way to it, a
    /// picture, or text.
    pub fn pasteable(&self) -> bool {
        let formats = self.view.clipboard().formats();
        self.copying.get() > 0
            || formats.contain_mime_type(MIME)
            || formats.contain_mime_type(JPEG)
            || formats.contains_type(gdk::Texture::static_type())
            || formats.contains_type(glib::Type::STRING)
    }

    /// The render thread's copy of what the Select tool held on `page` landed, with its `json`. A
    /// paste asked for while it was on its way is made now, from the clipboard it just filled.
    pub(super) fn clipped(
        self: &Rc<Self>,
        page: usize,
        clips: Vec<Clip>,
        json: Vec<u8>,
        how: Clipping,
    ) {
        if let Clipping::Duplicate((dx, dy)) = how {
            let step = [1.0, 0.0, 0.0, 1.0, dx, dy];
            let bounds = bounds_of(&clips);
            let size = self.page_size(page).unwrap_or((f32::MAX, f32::MAX));
            return self.paste_clips(page, clips, clamp_move(bounds, step, size));
        }
        self.copying.set(self.copying.get().saturating_sub(1));
        if !clips.is_empty() {
            // The first paste of a copy steps off it, of a cut lands where it was.
            let copied = (how == Clipping::Copy).then(|| hash(&json));
            let typed: Vec<&str> = (clips.iter())
                .filter_map(|clip| match clip {
                    Clip::Text(typed) => Some(typed.text.as_str()),
                    Clip::Ink { .. } | Clip::Image { .. } => None,
                })
                .collect();
            let text = (!typed.is_empty()).then(|| typed.join("\n"));
            // Ours first, then a picture of it for other applications, then its texts.
            let mut providers = vec![
                gdk::ContentProvider::for_bytes(MIME, &glib::Bytes::from_owned(json)),
                Copied::new(clips).upcast(),
            ];
            if let Some(text) = text {
                providers.push(gdk::ContentProvider::for_value(&text.to_value()));
            }
            let provider = gdk::ContentProvider::new_union(&providers);
            if let Err(e) = self.view.clipboard().set_content(Some(&provider)) {
                tracing::warn!("the clipboard would not take the drawing: {e}");
            }
            self.pasted.replace((copied, 0));
        }
        if self.copying.get() == 0
            && let Some(page) = self.pending_paste.take()
        {
            self.paste_at(page);
        }
    }

    /// Paste drawings from the clipboard, as strokes, texts and pictures of ours, held by the
    /// Select tool: where they were copied from, a step further down and right for each paste of
    /// the same copy, on the page the page's menu was opened on, else on the page being read. A
    /// picture from another application lands in the middle of what is on screen of that page,
    /// at its natural size up to half the page, and steps on the same way, and so does text,
    /// typed as the Text tool types it. Never off the paper.
    pub fn paste(self: &Rc<Self>) {
        let page = self.pointed.get().map(|(page, ..)| page);
        match self.copying.get() {
            0 => self.paste_at(page),
            _ => self.pending_paste.set(Some(page)),
        }
    }

    /// Our drawing first, then a JPEG's bytes where they are the source's own, which go into the
    /// file as they are, then any picture, decoded by GDK, and last text.
    fn paste_at(self: &Rc<Self>, page: Option<usize>) {
        let clipboard = self.view.clipboard();
        let tab = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let formats = clipboard.formats();
            if formats.contain_mime_type(MIME) {
                let Some(json) = read(&clipboard, MIME).await else {
                    return;
                };
                // Read on a worker: a picture's is megabytes of base64, and a 4.3 MB JPEG's 5.8 MB
                // took 17 to 23 ms to read and hash (2026-12-12); an SVG's vectors are drawn again.
                let parse = move || {
                    let mut clips: Vec<Clip> = serde_json::from_slice(&json)?;
                    super::pictures::draw_vectors(&mut clips);
                    Ok::<_, serde_json::Error>((clips, hash(&json)))
                };
                let (clips, key) = match crate::work::off_thread("read the drawing", parse).await {
                    Some(Ok(read)) => read,
                    Some(Err(e)) => {
                        return tracing::warn!("the clipboard's drawing does not read: {e}");
                    }
                    None => return,
                };
                if let Some(tab) = tab.upgrade()
                    && !clips.is_empty()
                {
                    tab.land(clips, key, page);
                }
                return;
            }
            // A source offering PNG too encodes both from its pixels, GTK's from every image
            // it copies, and its JPEG would lose detail and every clear pixel.
            let jpeg = match formats.contain_mime_type(JPEG) && !formats.contain_mime_type(PNG) {
                true => read(&clipboard, JPEG).await.and_then(Incoming::jpeg),
                false => None,
            };
            let incoming = match jpeg {
                Some(jpeg) => Some(jpeg),
                None => picture(&clipboard).await,
            };
            if let Some(incoming) = incoming {
                if let Some(tab) = tab.upgrade() {
                    tab.land_picture(incoming, page);
                }
                return;
            }
            let text = (clipboard.read_text_future().await)
                .inspect_err(|e| tracing::debug!("no text on the clipboard: {e}"))
                .ok()
                .flatten();
            if let (Some(tab), Some(text)) = (tab.upgrade(), text) {
                tab.land_text(&text, page);
            }
        });
    }

    /// Where `clips`, the copy `key` on the clipboard, go: see [`PdfTab::paste`].
    fn land(&self, clips: Vec<Clip>, key: u64, page: Option<usize>) {
        let page = page.unwrap_or_else(|| self.current_page());
        let d = self.step(key);
        let size = self.page_size(page).unwrap_or((f32::MAX, f32::MAX));
        let m = clamp_move(bounds_of(&clips), [1.0, 0.0, 0.0, 1.0, d, d], size);
        self.paste_clips(page, clips, m);
    }

    /// Where a picture from another application goes: see [`PdfTab::paste`].
    fn land_picture(&self, incoming: Incoming, page: Option<usize>) {
        let page = page.unwrap_or_else(|| self.current_page());
        let Some(size) = self.page_size(page) else {
            return;
        };
        let middle = self.middle_shown(page, size);
        let d = self.step(incoming.key);
        let place = incoming.place(middle, size);
        let clip = Clip::Image {
            place,
            picture: incoming.picture,
        };
        let m = clamp_move(clip.bounds(), [1.0, 0.0, 0.0, 1.0, d, d], size);
        self.paste_clips(page, vec![clip], m);
    }

    /// Where text from another application goes, as a text of ours in the Text tool's size and
    /// colour: see [`PdfTab::paste`]. A tab is four spaces, and what Helvetica cannot set is left
    /// out, as typing leaves it out, so text with nothing left to set types nothing.
    fn land_text(&self, text: &str, page: Option<usize>) {
        let text: String = (text.replace("\r\n", "\n").replace('\r', "\n"))
            .replace('\t', "    ")
            .chars()
            .filter(|&c| typeable(c))
            .collect();
        let text = text.trim_end().to_string();
        let page = page.unwrap_or_else(|| self.current_page());
        let Some(size) = self.page_size(page).filter(|_| !text.trim().is_empty()) else {
            return;
        };
        let d = self.step(hash(text.as_bytes()));
        let typed = Typed {
            at: (0.0, 0.0),
            text,
            style: self.view.text_style(),
        };
        let (box_of, (x, y)) = (typed.bounds(), self.middle_shown(page, size));
        let at = (x - box_of.width() / 2.0, y - box_of.height() / 2.0);
        let clip = Clip::Text(Typed { at, ..typed });
        // Wholly on the paper, a line too long for it running off the right edge alone.
        let m = clamp_onto(clip.bounds(), [1.0, 0.0, 0.0, 1.0, d, d], size);
        self.paste_clips(page, vec![clip], m);
    }

    /// The middle of what is on screen of `page`, `size` points big, or of the page while none
    /// of it is.
    fn middle_shown(&self, page: usize, size: (f32, f32)) -> (f32, f32) {
        let shown = (self.view.visible_part(page))
            .unwrap_or(accent_core::pdf::Rect::from_corners((0.0, 0.0), size));
        (
            (shown.left + shown.right) / 2.0,
            (shown.top + shown.bottom) / 2.0,
        )
    }

    /// The picture file `path` put onto `page` as a paste of it lands there, read on a worker:
    /// Insert Picture…, past its dialog. The window picks Select up for it, or says it does not
    /// read as an image ([`PdfTab::connect_pictured`]).
    pub fn insert_picture_file(self: &Rc<Self>, path: std::path::PathBuf, page: usize) {
        let tab = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let read = move || Incoming::file(&path);
            let read = crate::work::off_thread("read the picture", read).await;
            let Some(tab) = tab.upgrade() else { return };
            let incoming = read.flatten();
            let landed = usize::from(incoming.is_some());
            if let Some(incoming) = incoming {
                tab.land_picture(incoming, Some(page));
            }
            if let Some(f) = tab.on_pictured.get() {
                f(&tab, landed, 1 - landed);
            }
        });
    }

    /// How far down and right the paste of the copy `key` goes: none for its first, one step
    /// further for each after it.
    fn step(&self, key: u64) -> f32 {
        let mut pasted = self.pasted.borrow_mut();
        match pasted.0 == Some(key) {
            true => pasted.1 += 1,
            false => *pasted = (Some(key), 0),
        }
        pasted.1 as f32 * STEP
    }

    /// `clips` drawn onto `page` under `m`, held by the Select tool at once under the names the
    /// render thread will list them by.
    pub(super) fn paste_clips(&self, page: usize, clips: Vec<Clip>, matrix: Matrix) {
        if clips.is_empty() {
            return;
        }
        let names: Vec<u32> = clips.iter().map(|_| fresh_id()).collect();
        let items = (clips.iter().zip(&names))
            .map(|(clip, &id)| match clip {
                // Moved by its place alone, its bytes not copied.
                Clip::Image { place, .. } => Picked::placed(id, then(*place, matrix)),
                clip => picked_of(&clip.under(matrix), id),
            })
            .collect();
        self.view.pick(page, items);
        self.ask(Request::Paste {
            page,
            clips,
            matrix,
            names,
        });
    }

    /// Keep the ring's Paste in step with the clipboard while the tab lives.
    pub(super) fn watch_clipboard(self: &Rc<Self>) {
        let tab = Rc::downgrade(self);
        let watch = self.view.clipboard().connect_changed(move |_| {
            if let Some(tab) = tab.upgrade() {
                tab.sync_commands();
            }
        });
        self.clip_watch.replace(Some(watch));
    }

    /// Show on the ring what can be done with what the Select tool holds, its colours among it,
    /// and Paste while there is something to paste.
    pub(super) fn sync_commands(&self) {
        let picked = self.view.picked().is_some();
        let colours = self.view.picked_colours();
        self.ring.set_selection(picked, colours, self.pasteable());
    }
}

/// What tells one copy on the clipboard from another: its bytes, hashed.
fn hash(bytes: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::hash::DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

/// The box round every clip.
fn bounds_of(clips: &[Clip]) -> accent_core::pdf::Rect {
    (clips.iter().map(Clip::bounds))
        .reduce(accent_core::pdf::Rect::union)
        .unwrap_or(accent_core::pdf::Rect::ZERO)
}

/// A clip as the Select tool holds it until the render thread lists it under `id`.
fn picked_of(clip: &Clip, id: u32) -> Picked {
    match clip {
        Clip::Ink { points, style } => Picked {
            id,
            points: points.clone(),
            bounds: clip.bounds(),
            style: *style,
            kind: Kind::Stroke,
            recolourable: true,
        },
        Clip::Text(typed) => {
            let [r, g, b] = typed.style.rgb;
            Picked {
                id,
                points: Vec::new(),
                bounds: typed.bounds(),
                style: InkStyle {
                    width: 0.0,
                    rgba: [r, g, b, 255],
                    multiply: false,
                },
                kind: Kind::Text,
                recolourable: true,
            }
        }
        Clip::Image { place, .. } => Picked::placed(id, *place),
    }
}

/// The picture on `clipboard`, decoded by GDK and read on a worker, or `None` when it holds none.
async fn picture(clipboard: &gdk::Clipboard) -> Option<Incoming> {
    let texture = (clipboard.read_texture_future().await)
        .inspect_err(|e| tracing::debug!("no picture on the clipboard: {e}"))
        .ok()??;
    let read = move || Incoming::pasted(&texture);
    crate::work::off_thread("read the pasted picture", read).await?
}

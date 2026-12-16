//! What crosses the channel between the tab and the thread that renders its document.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::Sender;

use accent_api::PdfLink;
use accent_core::pdf;
use accent_core::search::Options;

use super::cache::{TileKey, Want};

/// Where every note link that highlights a document lands, per page: the quads to paint and the
/// index of the link each came from.
pub type Highlights = HashMap<usize, Vec<(Vec<accent_core::pdf::Rect>, usize)>>;

pub use accent_core::pdf::{Clip, NamedInk, NamedPicture, NamedText, fresh_id};

/// What a copy of the strokes and texts the Select tool holds is for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Clipping {
    /// The clipboard.
    Copy,
    /// The clipboard, the strokes and texts copied taken off the page as one step.
    Cut,
    /// Pasted again this far across and down from them, in page points, the clipboard left
    /// alone: a step down and right, or where a Ctrl+drag dropped them.
    Duplicate((f32, f32)),
}

/// One report of a partial eraser across a stroke: the line it moved along, its radius, and the
/// names the widget gave the pieces it worked out would be left, in order.
pub struct Pass {
    pub from: (f32, f32),
    pub to: (f32, f32),
    pub radius: f32,
    pub pieces: Vec<u32>,
}

/// What the render thread sends back. Every variant is `Send`, because each one travels to the
/// main loop inside its own idle callback.
pub enum Reply {
    Tile(TileKey, accent_core::pdf::RgbaImage),
    Lowres {
        page: u32,
        theme: pdf::Theme,
        image: accent_core::pdf::RgbaImage,
    },
    /// The band of a page the link preview asked for, as [`Request::Band`] named it.
    Band {
        page: usize,
        rect: (i32, i32, i32, i32),
        image: accent_core::pdf::RgbaImage,
    },
    Links(usize, Vec<accent_core::pdf::Link>),
    /// One page's form fields, each widget with the field it shows, answered with its links and
    /// its comments.
    Fields(usize, Vec<pdf::FormField>),
    /// What the form as a whole says, `None` for a document without one: answered with the
    /// bookmarks, on opening, a read and a page edit.
    Form(Option<pdf::Form>),
    /// What other readers wrote on one page, answered with its links.
    Comments(usize, Vec<pdf::Comment>),
    /// One page's glyphs and their boxes, for selecting text on it.
    Text(usize, Vec<accent_core::pdf::Glyph>),
    /// Where a link from another PDF leads in this one, the page and the y down it; `None` for
    /// a place it has not.
    Destination(pdf::Remote, Option<(usize, Option<f32>)>),
    /// The bookmarks, and what the document says about itself, which changes with them: on
    /// opening, a read and a page edit.
    Outline(Vec<accent_core::pdf::Outline>, accent_core::pdf::Info),
    /// One page's matches for the query identified by `query`, each its mark
    /// (`PdfDoc::search_marks`); a later one abandons it.
    Found {
        query: u64,
        page: usize,
        hits: Vec<accent_core::pdf::Rect>,
    },
    /// The search identified by `query` has looked at every page.
    Searched(u64),
    /// The file was read: these are its page sizes. The first one arrives when the document is
    /// opened, which is why a tab can be on screen before anything is known about it.
    Reloaded(Vec<(f32, f32)>),
    /// Page sizes and remapping after an edit, including its inverse for Undo. Retain surviving
    /// renders instead of [`Reply::Reloaded`]'s full invalidation. `step` is stable across the
    /// edit, Undo and Redo.
    Repaged {
        sizes: Vec<(f32, f32)>,
        edit: pdf::PageEdit,
        step: u32,
    },
    /// The pages of the PDF called `name` went in, this many of them, or why they could not.
    /// [`Reply::Repaged`] has come first, for the edit they made.
    Imported {
        name: String,
        pages: Result<usize, String>,
    },
    /// Where every note link that highlights this document lands on the page today, and which
    /// link each one is. The whole map every time, so a stale page cannot survive underneath.
    Highlights(Highlights),
    /// An export finished: how many annotations it wrote, or why it could not.
    Exported(Result<usize, String>),
    /// Every ink stroke of one page with its box and style, and every text and picture of ours
    /// on it, for the eraser to find, the Select tool to take hold of and the Text tool to type
    /// again, and how many erases the thread had answered when it read them: a list read before
    /// an erase still on its way is of the page before it.
    Inks {
        page: usize,
        inks: Vec<NamedInk>,
        texts: Vec<NamedText>,
        pictures: Vec<NamedPicture>,
        erases: u64,
    },
    /// Strokes, texts and pictures of `page` as plain geometry, in the order they are drawn in,
    /// for what `how` says, and for a copy or a cut the clipboard's JSON of them, made here
    /// since a picture's is megabytes of base64.
    Clipped {
        page: usize,
        clips: Vec<Clip>,
        json: Vec<u8>,
        how: Clipping,
    },
    /// Another editor's strokes of `page` a recolour drew again as ours: each one's name, and
    /// the names of the strokes of ours in its place.
    Redrawn {
        page: usize,
        pieces: Vec<pdf::Renamed>,
    },
    /// Whether there is anything for Undo to take back and for Redo to put back.
    History {
        undo: bool,
        redo: bool,
    },
    /// Changed annotation area in page points. Invalidate only intersecting tiles so a small
    /// stroke does not rerender the viewport. With the stroke just drawn under its id, which is
    /// all that changed of the page's strokes, links and comments: the tools add it to their list
    /// rather than have the page read again.
    PageChanged(usize, pdf::Rect, Option<NamedInk>),
    /// The file now on disk is ours, and this is its etag — which is how the tab tells its own
    /// write from someone else's and does not reload over strokes drawn since — and whether it
    /// carried a page edit, which changes the file's text where ink does not, and how many of
    /// its first bytes are the file it read, its section following them (`PdfDoc::base_len`).
    Saved {
        etag: accent_core::fs::Etag,
        paged: bool,
        base_len: Option<u64>,
    },
    /// The drawing could not be written, and why. A read-only file used to swallow every stroke
    /// silently until the tab closed.
    SaveFailed(String),
    /// The document could not be opened at all, with the reason to show in its place.
    Failed(String),
    /// The file was written into under the open document, which reads it as it goes: nothing
    /// more comes from this one until the file is read again.
    Changed,
}

/// Identify the view requesting tiles so a newer request replaces only its own batch. Other
/// views may not request unchanged tile lists again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asker {
    Reader,
    Strip,
}

/// What the render thread is asked for.
pub enum Request {
    /// Visible tiles first, then one viewport of prefetch. A newer batch replaces an older one
    /// from the same view.
    ///
    /// The colours are resolved by the caller, not here: `theme.rs` keeps the chosen theme in
    /// thread-local state, so a render thread asking it would always get the default.
    Tiles {
        from: Asker,
        scale: f32,
        theme: pdf::Theme,
        wants: Vec<Want>,
    },
    /// The part of one page the Ctrl-hover link preview shows, `rect` its `(x, y, w, h)` in
    /// device pixels of the page at `scale` device pixels per point.
    Band {
        page: usize,
        scale: f32,
        rect: (i32, i32, i32, i32),
        theme: pdf::Theme,
    },
    /// One page's links, and its form fields and comments with them.
    Links(usize),
    /// Every page's comments from this page on, for the Outline pane's list. A batch, as a
    /// search is: a newer one replaces it, and anything else is a detour it resumes after.
    Comments(usize),
    /// The glyphs of one page, so text on it can be selected.
    Text(usize),
    /// Where a link from another PDF leads in this one.
    Destination(pdf::Remote),
    /// Where page `page` as it is shown has SyncTeX's points, which `done` hears, or finds its
    /// sender gone for a page the document has not.
    TexPage {
        page: usize,
        done: Sender<pdf::TexPage>,
    },
    Outline,
    Search {
        query: u64,
        text: String,
        /// The find bar's Match Case and Match Whole Word.
        options: Options,
        /// The page the search starts on, the one being read, so its first hit is found first.
        /// It walks on to the end and wraps round to the page before this one.
        from: usize,
        /// How many pages from `from` have been looked at. A query the reader interrupted comes
        /// back with this moved on, so it finishes the document instead of stopping where it was
        /// pushed aside.
        walked: usize,
    },
    /// Where the note links that highlight this document land on the page today.
    Highlights(Vec<PdfLink>),
    /// Write those links into the file as real `/Highlight` annotations, in `color`.
    Export {
        links: Vec<PdfLink>,
        color: [u8; 3],
    },
    /// Write the document as it now stands, with those links as `/Highlight` annotations in
    /// `color`, to `dest`: a copy, the file this thread reads left as it is. `done` hears how it
    /// went.
    Copy {
        links: Vec<PdfLink>,
        color: [u8; 3],
        dest: PathBuf,
        done: Sender<Result<(), String>>,
    },
    /// One free-hand stroke, in that page's own points, drawn the way its tool draws at `scale`
    /// pixels per point.
    Ink {
        page: usize,
        points: Vec<(f32, f32)>,
        style: pdf::InkStyle,
        scale: f32,
    },
    /// One shape, drawn the way the pen draws.
    Shape {
        page: usize,
        shape: pdf::Shape,
        style: pdf::InkStyle,
    },
    /// Take one stroke off a page, named by its id — whole, or with `partial` only what that pass
    /// of the eraser covered, the rest kept as pieces of their own. Which stroke the eraser passed
    /// over is decided on the main thread, against the list the tab already holds; `joined` is
    /// that the same drag took one already, which makes the two one step for Undo.
    Erase {
        page: usize,
        id: u32,
        joined: bool,
        partial: Option<Pass>,
    },
    /// Every ink stroke and text of ours of a page, for the eraser and the Select and Text tools.
    Inks(usize),
    /// Text typed onto a page, its box's top-left corner at `at`, in that page's own points.
    Type {
        page: usize,
        at: (f32, f32),
        text: String,
        style: pdf::TextStyle,
    },
    /// A text of ours, named by its id, typed again: it says `text` in `style` now.
    Retype {
        page: usize,
        id: u32,
        text: String,
        style: pdf::TextStyle,
    },
    /// Move, stretch or turn strokes and texts of a page, named by their ids, as one step. Each
    /// keeps its place in the page's `/Annots`.
    Transform {
        page: usize,
        ids: Vec<u32>,
        matrix: pdf::Matrix,
    },
    /// Take strokes and texts off a page, named by their ids, as one step.
    Delete {
        page: usize,
        ids: Vec<u32>,
    },
    /// Give strokes and texts of a page, named by their ids, the colour `rgb`, as one step.
    /// Another editor's stroke is drawn again as ours, answered with [`Reply::Redrawn`].
    Recolour {
        page: usize,
        ids: Vec<u32>,
        rgb: [u8; 3],
    },
    /// Strokes, texts and pictures of a page, named by their ids, as plain geometry for what `how`
    /// says, answered with [`Reply::Clipped`]; a cut takes off what it copied, as one step.
    Clip {
        page: usize,
        ids: Vec<u32>,
        how: Clipping,
    },
    /// Draw `clips` onto a page under `matrix` as strokes, texts and pictures of ours, each under
    /// the name `names` gives it, as one step.
    Paste {
        page: usize,
        clips: Vec<Clip>,
        matrix: pdf::Matrix,
        names: Vec<u32>,
    },
    /// Draw strokes, texts and pictures of a page, named by their ids, onto the page `onto` under
    /// `matrix`, which takes them from the one page's points into the other's, and take them off
    /// their page unless `copy`, as one step: a drag of a selection over a page break. The copies'
    /// names go back as [`Reply::Redrawn`] of `onto`.
    Carry {
        page: usize,
        ids: Vec<u32>,
        onto: usize,
        matrix: pdf::Matrix,
        copy: bool,
    },
    /// Fill in the form field `field`, the terminal field's object, with `value`, as one step.
    Fill {
        field: pdf::Ref,
        value: pdf::FieldValue,
    },
    /// Put the fields a Reset Form names back to their defaults, as one step.
    Reset(pdf::Reset),
    /// Put blank pages in, take pages out or move them, one edit after another, as one step.
    Pages(Vec<pdf::PageEdit>),
    /// Put the pages of the PDF at `source`, called `name`, in at page `at`, after the last
    /// page for `None`: every page of a PDF dropped onto this one, or the pages `pages` alone of
    /// one pages were copied from.
    Import {
        at: Option<usize>,
        source: PathBuf,
        pages: Option<Vec<usize>>,
        name: String,
    },
    /// Take back the last step drawn, erased or moved, or the last page edit, in this session.
    Undo,
    /// Make the last step Undo took back again.
    Redo,
    /// Write the drawn-on document out, if anything was drawn since the last time. The channel,
    /// where there is one, is told when that is done — which is what the window close waits on.
    Save(Option<Sender<()>>),
    Reload,
    /// A rename landed: read and write this path from now on. The document itself is untouched —
    /// a rename moves no bytes — so nothing is re-opened and no tile is thrown away.
    Retarget(PathBuf),
}

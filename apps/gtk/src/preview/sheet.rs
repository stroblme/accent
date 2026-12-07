//! A sheet: a note's page written for paper and never shown, which `export::paper` typesets
//! into a PDF. It is the preview's own page, written by the same writer in the same tags, so the
//! paper shows what the preview shows; only what paper cannot hold differs. Its ink is paper's,
//! its links into the vault and its tags go nowhere, a saved search is its query, a table is kept
//! for the typesetter rather than made a widget, a picture is read whole in paper's look and its
//! code is coloured in Light's scheme.
//!
//! The typesetter walks the sheet's text a line at a time ([`Preview::paragraphs`]): each line
//! one paragraph with its runs of tags, its objects, its links and anchors on paper, what it is to
//! the paginator and how its decoration reads it.

use super::text::Glyph;
use super::view::{Decor, Line, PreviewView};
use super::{Find, Page, Preview, Wiring, figure};
use crate::preview::{Drawing, SheetTable};
use gtk::prelude::*;
use gtk::{cairo, gdk, pango};
use std::cell::RefCell;
use std::ops::Range;

/// What a sheet keeps beside its page.
pub(super) struct Sheet {
    /// Its text's width, in pixels.
    pub width: i32,
    /// What its tags measure their font in ([`paper_context`]).
    pub context: pango::Context,
    /// Its tables, in the text's order, each standing at a child anchor.
    pub tables: RefCell<Vec<SheetTable>>,
    /// The typesetter waiting for the page to be whole ([`Preview::whole`]).
    pub woken: RefCell<Option<futures_channel::oneshot::Sender<()>>>,
    /// What a render that failed said.
    pub failed: RefCell<Option<String>>,
}

/// Where a link on paper goes: out of the vault, or to an anchor on the page by its name.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Target {
    Uri(String),
    Anchor(String),
}

/// What a line is to the paginator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A heading's at a level from 1, never left at a page's foot.
    Heading(usize),
    /// A caption over what follows, a mermaid fence's or a saved search's, kept with it too.
    Caption,
    /// A code block's, whose lines go to a page together where they fit one.
    Code,
    /// A conflict block's, as a code block's.
    Conflict,
    /// A notebook's output text's, whose lines a page cut leaves two of on either side.
    Output,
    /// The table [`Preview::tables`] holds at this index, alone on its line.
    Table(usize),
    Prose,
}

/// Something in a line's text that is no text, a U+FFFC: where it is in its paragraph's bytes,
/// how large it is in pixels, and what draws it.
pub(crate) struct Embedded {
    pub at: usize,
    pub size: (i32, i32),
    pub draw: Draw,
}

pub(crate) enum Draw {
    /// A picture; its missing-image sign is a [`Draw::Paintable`].
    Figure(Drawing),
    /// A callout's icon, by its name in the icon theme, in the accent.
    Icon(&'static str),
    /// A formula, a task's box or a missing-image sign, its snapshot drawn as it is.
    Paintable(gdk::Paintable),
    /// The table [`Preview::tables`] holds at this index.
    Table(usize),
}

/// A line of a sheet's text: one paragraph of Pango.
pub(crate) struct Para {
    /// Its text, its line break left out.
    pub text: String,
    /// Each run of it in one set of tags: where it ends in `text`'s bytes and its tags, lowest
    /// priority first. The last ends past the text, at its line break's end, whose tags GTK
    /// measures an empty line in. The first's tags set the paragraph's values.
    pub runs: Vec<(usize, Vec<gtk::TextTag>)>,
    pub objects: Vec<Embedded>,
    /// Its links on paper, by their bytes.
    pub links: Vec<(Range<usize>, Target)>,
    /// The anchors on it: a heading's slug, a block id, a footnote, by its byte.
    pub anchors: Vec<(String, usize)>,
    pub kind: Kind,
    /// The page's block it is in, counted from 0.
    pub block: usize,
    /// How its decoration reads it, its place left at 0 for the typesetter to fill.
    pub decor: Line,
}

/// A context to lay paper out in, in `font`: 96 pixels to the inch whatever the screen's, its
/// glyphs neither hinted nor put on whole pixels, as a PDF draws them.
fn paper_context(font: &str) -> pango::Context {
    let context = pangocairo::FontMap::default().create_context();
    if let Ok(mut options) = cairo::FontOptions::new() {
        options.set_hint_style(cairo::HintStyle::None);
        options.set_hint_metrics(cairo::HintMetrics::Off);
        pangocairo::functions::context_set_font_options(&context, Some(&options));
    }
    pangocairo::functions::context_set_resolution(&context, 96.0);
    context.set_round_glyph_positions(false);
    context.set_font_description(&pango::FontDescription::from_string(font));
    context
}

impl Preview {
    /// A sheet `width` pixels wide, its prose in `font` (Preferences' Preview Font, `None` the
    /// document font), wired to the window by `wiring`.
    pub(crate) fn sheet(wiring: &Wiring, font: Option<&str>, width: i32) -> Preview {
        let prose = font.map_or_else(crate::platform::document_font, str::to_string);
        let sheet = Sheet {
            width,
            context: paper_context(&prose),
            tables: RefCell::default(),
            woken: RefCell::default(),
            failed: RefCell::default(),
        };
        let page = Page::new(PreviewView::new(), wiring, None, Some(sheet));
        page.prose_font.replace(font.map(str::to_string));
        page.set_zoom(1.0);
        page.restyle();
        Preview {
            root: page.view.clone().upcast(),
            find: Find::new(&page),
            page,
        }
    }

    /// Once the render is all in and every picture read, with its code in paper's colours: what
    /// the typesetter waits for. `Err` with what a render that failed said.
    pub(crate) async fn whole(&self) -> Result<(), String> {
        let page = &self.page;
        let Some(sheet) = &page.sheet else {
            return Ok(());
        };
        while !(page.settled.get() && page.figures.idle()) {
            let (woken, wait) = futures_channel::oneshot::channel();
            sheet.woken.replace(Some(woken));
            let _ = wait.await;
        }
        if let Some(why) = sheet.failed.borrow().clone() {
            return Err(why);
        }
        crate::codeblocks::restyle_for_paper(&page.buffer);
        Ok(())
    }

    /// The context the sheet's text is measured in, in its prose's font.
    pub(crate) fn context(&self) -> pango::Context {
        self.page.context()
    }

    /// The prose's size in pixels.
    pub(crate) fn px(&self) -> f64 {
        self.page.px.get()
    }

    /// The tables, in the text's order, taken from the sheet.
    pub(crate) fn tables(&self) -> Vec<SheetTable> {
        (self.page.sheet.as_ref()).map_or_else(Vec::new, |s| s.tables.take())
    }

    /// What `f` makes of the decorations' tags and colours.
    pub(crate) fn decor<R>(&self, f: impl FnOnce(&Decor) -> R) -> Option<R> {
        self.page.view.decor().as_ref().map(f)
    }

    /// The text, a line at a time.
    pub(crate) fn paragraphs(&self) -> impl Iterator<Item = Para> + '_ {
        Walk::new(&self.page)
    }
}

impl Page {
    /// Tell a typesetter waiting for the sheet to be whole to look again.
    pub(super) fn wake(&self) {
        let woken = self.sheet.as_ref().and_then(|s| s.woken.take());
        if let Some(woken) = woken {
            let _ = woken.send(());
        }
    }
}

/// A walk over a sheet's lines, with the blocks' starts and their links and anchors on paper,
/// each by its characters in the buffer.
struct Walk<'a> {
    page: &'a Page,
    /// The next line's start, `None` past the last.
    at: Option<gtk::TextIter>,
    starts: Vec<i32>,
    block: usize,
    links: Vec<(Range<i32>, Target)>,
    anchors: Vec<(i32, String)>,
    /// The tables met so far.
    tables: usize,
}

impl Walk<'_> {
    fn new(page: &Page) -> Walk<'_> {
        let (mut starts, mut links, mut anchors) = (Vec::new(), Vec::new(), Vec::new());
        for shown in page.shown.borrow().iter() {
            let start = page.buffer.iter_at_mark(&shown.mark).offset();
            starts.push(start);
            for (range, href) in &shown.facts.links {
                if let Some(target) = page.paper_target(href) {
                    links.push((start + range.start..start + range.end, target));
                }
            }
            for (name, at) in &shown.facts.ids {
                anchors.push((start + at, name.clone()));
            }
        }
        links.sort_by_key(|(range, _)| range.start);
        anchors.sort_by_key(|(at, _)| *at);
        Walk {
            page,
            at: Some(page.buffer.start_iter()),
            starts,
            block: 0,
            links,
            anchors,
            tables: 0,
        }
    }

    /// What draws the object at `at`.
    fn object(&mut self, at: &gtk::TextIter) -> Option<(Draw, (i32, i32))> {
        if at.child_anchor().is_some() {
            self.tables += 1;
            return Some((Draw::Table(self.tables - 1), (0, 0)));
        }
        let paintable = at.paintable()?;
        let size = (paintable.intrinsic_width(), paintable.intrinsic_height());
        let drawing = paintable
            .downcast_ref::<figure::Figure>()
            .map(|f| f.drawing());
        let draw = if let Some(drawing) = drawing.filter(|d| !matches!(d, Drawing::Missing)) {
            Draw::Figure(drawing)
        } else if let Some(icon) = paintable.downcast_ref::<Glyph>().and_then(Glyph::icon) {
            Draw::Icon(icon)
        } else {
            Draw::Paintable(paintable)
        };
        Some((draw, size))
    }
}

impl Iterator for Walk<'_> {
    type Item = Para;

    fn next(&mut self) -> Option<Para> {
        let start = self.at.take().filter(|at| !at.is_end())?;
        let buffer = &self.page.buffer;
        let mut end = start;
        if end.forward_line() {
            self.at = Some(end);
        }
        let from = start.offset();
        while self.starts.get(self.block + 1).is_some_and(|&s| s <= from) {
            self.block += 1;
        }
        // The line, its break included, run by run.
        let (mut text, mut runs, mut objects) = (String::new(), Vec::new(), Vec::new());
        let mut i = start;
        while i < end {
            let mut next = i;
            next.forward_to_tag_toggle(None::<&gtk::TextTag>);
            if next > end {
                next = end;
            }
            let chunk = buffer.slice(&i, &next, true);
            let objects_in = chunk.char_indices().enumerate();
            for (n, (byte, _)) in objects_in.filter(|(_, (_, c))| *c == '\u{fffc}') {
                let at = buffer.iter_at_offset(i.offset() + n as i32);
                if let Some((draw, size)) = self.object(&at) {
                    let at = text.len() + byte;
                    objects.push(Embedded { at, size, draw });
                }
            }
            text.push_str(&chunk);
            runs.push((text.len(), i.tags()));
            i = next;
        }
        if runs.is_empty() {
            runs.push((0, start.tags()));
        }
        if text.ends_with('\n') {
            text.pop();
        }
        let to = from + text.chars().count() as i32;
        // A character's offset on the line as the byte it starts at.
        let byte = |offset: i32| {
            let chars = (offset - from).clamp(0, to - from) as usize;
            text.char_indices()
                .nth(chars)
                .map_or(text.len(), |(b, _)| b)
        };
        let links = (self.links.iter())
            .filter(|(range, _)| range.start < to && range.end > from)
            .map(|(range, target)| (byte(range.start)..byte(range.end), target.clone()))
            .collect();
        let anchors = (self.anchors.iter())
            .filter(|(at, _)| (from..=to).contains(at))
            .map(|(at, name)| (name.clone(), byte(*at)))
            .collect();
        let tags = &self.page.tags;
        let has = |tag: &gtk::TextTag| start.has_tag(tag);
        let kind = match objects.as_slice() {
            [
                Embedded {
                    draw: Draw::Table(i),
                    ..
                },
            ] if text == "\u{fffc}" => Kind::Table(*i),
            _ if tags.headings.iter().any(has) => {
                Kind::Heading(1 + tags.headings.iter().position(has).unwrap_or(0))
            }
            _ if has(&tags.codeblock) => Kind::Code,
            _ if self.page.outputs.get().is_some_and(|o| has(&o.text)) => Kind::Output,
            _ if tags
                .sides
                .iter()
                .any(|(body, label)| has(body) || has(label)) =>
            {
                Kind::Conflict
            }
            _ if has(&tags.caption) => Kind::Caption,
            _ => Kind::Prose,
        };
        let decor = self.page.view.decor();
        let decor = (decor.as_ref()).map_or_else(Line::default, |d| d.line(&start, 0.0, 0.0));
        Some(Para {
            text,
            runs,
            objects,
            links,
            anchors,
            kind,
            block: self.block,
            decor,
        })
    }
}

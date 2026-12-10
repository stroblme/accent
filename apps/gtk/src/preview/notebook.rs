//! A notebook's outputs on its sheet (`Preview::render_notebook`), each in the form core's `pick`
//! gives the tab and the HTML page (DESIGN.md, Notebook): a picture read from its data, never
//! recoloured; a data frame as a table, a merged header's text in its first cell; text in
//! monospace in the light terminal palette's colours, with no box around it, stderr and a
//! traceback tinted; and what only a script draws as the dimmed line saying what it was. Markdown
//! and a formula that parses come as blocks of their own (`Notebook::page`).

use super::text::Writer;
use super::{Page, figure, table};
use accent_core::notebook::output::{self, Form, Output, Table};
use gtk::gdk;
use gtk::prelude::*;
use pulldown_cmark::Alignment;

/// The tags an output's text is set in, made the first time a page writes one.
pub(super) struct Tags {
    /// Monospace at a code block's size, wrapped between any two characters as one is.
    pub text: gtk::TextTag,
    /// The tint behind stderr's and a traceback's lines, the HTML page's, its text 6 px inside it
    /// either side as that page pads it; paper draws it 4 px above the text and below
    /// (`export::paper::draw`).
    stderr: gtk::TextTag,
    /// The terminal's sixteen colours, paper's whatever the theme.
    ansi: [gtk::TextTag; 16],
}

impl Tags {
    fn new(table: &gtk::TextTagTable) -> Tags {
        let palette = crate::theme::paper_palette();
        let rgba = |n: usize| gdk::RGBA::parse(palette[n]).unwrap_or(gdk::RGBA::BLACK);
        let tag = |f: &dyn Fn(&gtk::TextTag)| {
            let tag = gtk::TextTag::new(None);
            f(&tag);
            table.add(&tag);
            tag
        };
        Tags {
            text: tag(&|t| {
                t.set_family(Some("monospace"));
                t.set_scale(super::text::MONO);
                t.set_wrap_mode(gtk::WrapMode::Char);
            }),
            stderr: tag(&|t| {
                t.set_paragraph_background_rgba(Some(&crate::theme::at(rgba(1), 0.08)));
                // A sheet has no gutter, which a margin would replace.
                t.set_left_margin(6);
                t.set_right_margin(6);
            }),
            ansi: std::array::from_fn(|n| tag(&|t| t.set_foreground_rgba(Some(&rgba(n))))),
        }
    }
}

impl Page {
    /// The tags of [`output`]'s text.
    pub(super) fn outputs(&self) -> &Tags {
        self.outputs
            .get_or_init(|| Tags::new(&self.buffer.tag_table()))
    }
}

/// `out` at the writer: a picture where it is, anything else on lines of its own.
pub(super) fn output(w: &mut Writer, out: &Output) {
    match out {
        Output::Stream { stderr, text } => typed(w, &output::carriage(text), *stderr),
        Output::Error {
            name,
            value,
            traceback,
        } => typed(w, &output::error_text(name, value, traceback), true),
        Output::Data { items, .. } => match output::pick(items) {
            Some(Form::Picture { mime, data }) => figure::data(w, mime, data),
            Some(Form::Table(table)) => frame(w, &table),
            Some(Form::Json(text)) => typed(w, &text, false),
            // A formula that does not parse shows its source.
            Some(Form::Text(text) | Form::Latex(text) | Form::Markdown(text)) => {
                typed(w, text, false)
            }
            None => dimmed(w, &output::placeholder(items)),
        },
    }
}

/// `text` in monospace, its escape sequences as colours and bold, tinted for `stderr`.
fn typed(w: &mut Writer, text: &str, stderr: bool) {
    let page = w.page;
    let tags = page.outputs();
    let (plain, spans) = output::ansi(text);
    let plain = plain.trim_end_matches('\n');
    w.newline();
    w.push(&tags.text);
    if stderr {
        w.push(&tags.stderr);
    }
    let mut at = 0;
    for span in spans.iter().filter(|s| s.range.start < plain.len()) {
        let end = span.range.end.min(plain.len());
        w.text(&plain[at..span.range.start]);
        let colour = span.colour.and_then(|n| tags.ansi.get(usize::from(n)));
        let styles: Vec<&gtk::TextTag> = (colour.into_iter())
            .chain(span.bold.then_some(&page.tags.strong))
            .collect();
        styles.iter().for_each(|t| w.push(t));
        w.text(&plain[span.range.start..end]);
        styles.iter().for_each(|_| w.pop());
        at = end;
    }
    w.text(&plain[at..]);
    w.newline();
    if stderr {
        w.pop();
    }
    w.pop();
}

/// A data frame as a table of its cells, each column's values to the right as the tab sets them,
/// a merged header's text in the first cell it spans and the rest empty (user decision
/// 2026-12-07); then its notes, such as pandas' `5 rows × 3 columns`.
fn frame(w: &mut Writer, frame: &Table) {
    let page = w.page;
    if frame.rows > 0 && frame.cols > 0 {
        let mut rows: Vec<Vec<table::Cell>> = (0..frame.rows)
            .map(|_| (0..frame.cols).map(|_| table::Cell::default()).collect())
            .collect();
        for cell in &frame.cells {
            let spanned = (cell.row..(cell.row + cell.rows).min(frame.rows)).flat_map(|r| {
                (cell.col..(cell.col + cell.cols).min(frame.cols)).map(move |c| (r, c))
            });
            for (r, c) in spanned {
                rows[r][c].head = cell.header;
            }
            if let Some(first) = rows.get_mut(cell.row).and_then(|r| r.get_mut(cell.col)) {
                first.text(&page.tags, &[], &cell.text);
            }
        }
        table::insert(w, rows, &vec![Alignment::Right; frame.cols]);
    }
    for note in &frame.notes {
        dimmed(w, note);
    }
}

/// `text` dimmed, on a line of its own, as a picture on the web leaves its alt.
fn dimmed(w: &mut Writer, text: &str) {
    let page = w.page;
    w.newline();
    w.push(&page.tags.figure);
    w.text(text);
    w.newline();
    w.pop();
}

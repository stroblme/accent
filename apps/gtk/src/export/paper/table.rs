//! A sheet's table on paper, as the page's table lays its cells out (`preview::table`): columns
//! as wide as a browser makes them, each cell's text in the middle of its row, ruled as the
//! stylesheet's `th` and `td`, padded as its printout's are (2px 4px), the head bold. A table whose
//! columns at their narrowest are still wider than the text is scaled down to it as a whole.

use crate::preview::{SheetCell, SheetTable, Target, widths};
use gtk::pango;
use std::ops::Range;

/// A cell's links on paper, by their bytes in its text.
type Links = Vec<(Range<usize>, Target)>;

/// A rule's width, the stylesheet's.
pub(super) const RULE: f64 = 1.0;
/// A cell's padding on paper, above and below and either side: the printout's.
const PAD: (f64, f64) = (2.0, 4.0);

/// A table laid out: its columns' widths and rows, each with its rule, and the scale it is drawn
/// at, all in its own pixels before the scale.
pub(super) struct Laid {
    pub widths: Vec<f64>,
    pub rows: Vec<Row>,
    pub scale: f64,
    /// How many of its first rows are its head, which each page it is cut onto starts with.
    pub head: usize,
}

pub(super) struct Row {
    pub height: f64,
    pub cells: Vec<Cell>,
}

pub(super) struct Cell {
    pub layout: pango::Layout,
    /// Its text's top in the row, its text in the middle of it.
    pub top: f64,
    pub links: Links,
}

/// The markup that stands in for a link on paper: the prose's link look, the accent's colour
/// filled in.
fn link_span(accent: &str) -> String {
    format!("<span underline=\"single\" foreground=\"{accent}\">")
}

/// `cell` as markup Pango reads, its links' bytes in the text, and its text.
fn markup(cell: &SheetCell, accent: &str) -> (String, Links) {
    let plain = |piece: &str| pango::parse_markup(piece, '\0').map_or(0, |(_, text, _)| text.len());
    let (mut out, mut links, mut at) = (String::new(), Vec::new(), 0);
    let mut open: Option<(usize, Target)> = None;
    let mut rest = cell.markup.as_str();
    // A link's `<a>` and `</a>` stand between the runs the writer closes its spans around, so the
    // text between two of them is markup of its own.
    loop {
        let opens = rest.find("<a href=\"");
        let closes = rest.find("</a>");
        let next = match (opens, closes) {
            (Some(o), Some(c)) => Some(o.min(c)),
            (o, c) => o.or(c),
        };
        let Some(i) = next else {
            out.push_str(rest);
            break;
        };
        at += plain(&rest[..i]);
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        if let Some(after) = rest.strip_prefix("</a>") {
            out.push_str("</span>");
            if let Some((start, target)) = open.take() {
                links.push((start..at, target));
            }
            rest = after;
            continue;
        }
        let end = rest.find('>').map_or(rest.len(), |e| e + 1);
        let n = rest["<a href=\"".len()..end]
            .trim_end_matches("\">")
            .parse::<usize>();
        let target = n.ok().and_then(|n| cell.links.get(n).cloned().flatten());
        out.push_str(&match &target {
            Some(_) => link_span(accent),
            None => "<span>".to_string(),
        });
        open = target.map(|t| (at, t));
        rest = &rest[end..];
    }
    let bold = |m: String| match cell.head {
        true => format!("<b>{m}</b>"),
        false => m,
    };
    let out = format!("<span line_height=\"{}\">{}</span>", cell.line, bold(out));
    (out, links)
}

/// `table` laid out in `context` in the prose's `font` for a text `width` pixels wide, its links
/// in `accent`.
pub(super) fn lay(
    table: SheetTable,
    context: &pango::Context,
    font: &pango::FontDescription,
    width: f64,
    accent: &str,
) -> Laid {
    let s = f64::from(pango::SCALE);
    let mut rows: Vec<Vec<(pango::Layout, Links)>> = Vec::new();
    let mut columns: Vec<(i32, i32)> = Vec::new();
    let mut head = 0;
    for row in table.rows {
        if row.iter().all(|c| c.head) && rows.len() == head && !row.is_empty() {
            head += 1;
        }
        let mut cells = Vec::new();
        for (c, cell) in row.iter().enumerate() {
            let (text, links) = markup(cell, accent);
            let layout = pango::Layout::new(context);
            layout.set_font_description(Some(font));
            layout.set_markup(&text);
            layout.set_wrap(pango::WrapMode::Word);
            layout.set_alignment(match cell.align {
                gtk::Justification::Center => pango::Alignment::Center,
                gtk::Justification::Right => pango::Alignment::Right,
                _ => pango::Alignment::Left,
            });
            // Its narrowest, its longest word, and its widest, all on one line.
            layout.set_width(0);
            let least = layout.extents().1.width();
            layout.set_width(-1);
            let most = layout.extents().1.width();
            let side = 2.0 * PAD.1 + RULE;
            let (least, most) = (
                (f64::from(least) / s + side).ceil() as i32,
                (f64::from(most) / s + side).ceil() as i32,
            );
            match columns.get_mut(c) {
                Some(column) => *column = (column.0.max(least), column.1.max(most)),
                None => columns.push((least, most)),
            }
            cells.push((layout, links));
        }
        rows.push(cells);
    }
    let room = (width - RULE).max(1.0) as i32;
    let widths: Vec<f64> = widths(&columns, room).into_iter().map(f64::from).collect();
    let wide = RULE + widths.iter().sum::<f64>();
    let scale = (width / wide).min(1.0);
    let rows = rows
        .into_iter()
        .map(|cells| {
            let cells: Vec<(pango::Layout, Vec<_>)> = (cells.into_iter().zip(&widths))
                .map(|((layout, links), w)| {
                    let text = (w - 2.0 * PAD.1 - RULE).max(1.0);
                    layout.set_width((text * s) as i32);
                    (layout, links)
                })
                .collect();
            let tall = |l: &pango::Layout| f64::from(l.extents().1.height()) / s;
            let inner = cells.iter().map(|(l, _)| tall(l)).fold(0.0, f64::max);
            let cells = cells
                .into_iter()
                .map(|(layout, links)| Cell {
                    top: PAD.0 + (inner - tall(&layout)) / 2.0,
                    layout,
                    links,
                })
                .collect();
            Row {
                height: inner + 2.0 * PAD.0 + RULE,
                cells,
            }
        })
        .collect();
    Laid {
        widths,
        rows,
        scale,
        head,
    }
}

/// Where a cell's text starts in its column: after the padding.
pub(super) fn inset() -> f64 {
    PAD.1
}

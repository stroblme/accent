//! A typeset page drawn with cairo: on a PDF's page or a printout's sheet alike. First what lies
//! under the text, the boxes of code blocks, quotes and callouts and a rule's line as the view
//! paints them (`preview::boxes`), a conflict side's tint and a notebook output's; then the text
//! with Pango, its pictures, formulas and boxes in their places, and the tables; then the links
//! over it and the destinations its anchors are, which cairo turns into a PDF's links and named
//! destinations.

use super::paginate::Placed;
use super::table::{self, RULE};
use super::{Ink, Refer, Sheet, Typeset};
use crate::diagram::render::Drawn;
use crate::preview::{Boxed, Draw, Drawing, Kind, Line, Target, boxes};
use accent_drawio::Rect;
use gtk::prelude::*;
use gtk::{cairo, gdk, glib, pango};
use librsvg_rebind::prelude::*;

/// The bar beside a quote or a callout, and the rounding of a box, as the view's.
const BAR: f64 = 3.0;
const ROUND: f64 = 6.0;
/// The room inside a code block's box around its text, as the view's (`preview::text::PAD`).
const PAD: f64 = 12.0;
/// The room inside a notebook output's tint around its text, across and down: the HTML page's
/// `pre.nb-stderr` padding, the across part the tint's text margins (`preview::notebook`).
const TINT: (f64, f64) = (6.0, 4.0);

/// `rgba` as cairo's source.
fn source(cr: &cairo::Context, rgba: &gdk::RGBA) {
    cr.set_source_rgba(
        f64::from(rgba.red()),
        f64::from(rgba.green()),
        f64::from(rgba.blue()),
        f64::from(rgba.alpha()),
    );
}

/// A rectangle with its corners rounded by `radii`: top left, top right, bottom right, bottom
/// left.
fn rounded(cr: &cairo::Context, (x, y, w, h): (f64, f64, f64, f64), radii: [f64; 4]) {
    use std::f64::consts::{FRAC_PI_2, PI};
    let [tl, tr, br, bl] = radii.map(|r| r.min(w / 2.0).min(h / 2.0).max(0.0));
    cr.new_sub_path();
    cr.arc(x + w - tr, y + tr, tr, -FRAC_PI_2, 0.0);
    cr.arc(x + w - br, y + h - br, br, 0.0, FRAC_PI_2);
    cr.arc(x + bl, y + h - bl, bl, FRAC_PI_2, PI);
    cr.arc(x + tl, y + tl, tl, PI, 3.0 * FRAC_PI_2);
    cr.close_path();
}

/// A cairo tag's attribute string's quoted value: `'` and `\` escaped as its grammar says, a NUL
/// dropped, which cairo-rs would panic on.
pub(super) fn quoted(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for c in value.chars() {
        match c {
            '\0' => {}
            '\'' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

/// A link's attributes: its rectangles, in the PDF's points, and where it goes, `dest` naming the
/// destination of an anchor.
pub(super) fn link_attrs(rects: &[(f64, f64, f64, f64)], to: &str) -> String {
    let rects: Vec<String> = (rects.iter())
        .map(|(x, y, w, h)| format!("{x:.2} {y:.2} {w:.2} {h:.2}"))
        .collect();
    format!("rect=[{}] {to}", rects.join(" "))
}

/// A destination's attributes: its name and its place, in the PDF's points.
pub(super) fn dest_attrs(name: &str, (x, y): (f64, f64)) -> String {
    format!("name={} x={x:.2} y={y:.2}", quoted(name))
}

/// `uri` with every byte outside printable ASCII percent-encoded: cairo fails the whole PDF over a
/// URI holding any other (`TagError` at its finish).
pub(super) fn ascii_uri(uri: &str) -> String {
    let mut out = String::with_capacity(uri.len());
    for b in uri.bytes() {
        match b {
            0x21..=0x7e => out.push(char::from(b)),
            b => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// A destination's name: by number, so no slug needs quoting.
pub(super) fn dest_name(n: usize) -> String {
    format!("d{n}")
}

/// What a unit on a page is part of: a paragraph's line, or a table's row.
fn whose(set: &Typeset, at: &Placed) -> Refer {
    set.units[at.group][at.unit]
}

/// The paragraph `p` is in a run of a box kind that goes on past it, to `next`.
fn runs_on(set: &Typeset, p: usize, next: usize) -> bool {
    let (Some(a), Some(b)) = (set.paras.get(p), set.paras.get(next)) else {
        return false;
    };
    let d = a.para.decor;
    d.kind.is_some() && d.kind == b.para.decor.kind && !(d.gap || d.fence_bottom || d.callout_end)
}

/// The paragraph a unit is of, and whether it is that paragraph's first and its last.
fn ends(set: &Typeset, at: &Placed) -> (usize, bool, bool) {
    match whose(set, at) {
        Refer::Line(p, l) => (p, l == 0, l + 1 == set.paras[p].lines.len()),
        Refer::Row(p, t, r) => (p, r == 0, r + 1 == set.tables[t].rows.len()),
    }
}

/// How tall a unit is on the page.
fn height(set: &Typeset, at: &Placed) -> f64 {
    match whose(set, at) {
        Refer::Line(p, l) => set.paras[p].lines[l].height,
        Refer::Row(_, t, r) => set.tables[t].rows[r].height * set.tables[t].scale,
    }
}

/// Draw `page`'s units onto `cr`, which is in the page's points.
pub(super) fn page(cr: &cairo::Context, set: &Typeset, sheet: &Sheet, page: &[Placed]) {
    let s = super::PDF_POINT;
    let _ = cr.save();
    cr.scale(s, s);
    cr.translate(sheet.margin.0, sheet.margin.1);
    under(cr, set, sheet, page);
    for at in page {
        match whose(set, at) {
            Refer::Line(p, l) => line(cr, set, p, l, at.y),
            Refer::Row(p, t, r) => row(cr, set, p, t, r, at, page),
        }
    }
    let _ = cr.restore();
}

/// The boxes and tints under the page's text.
fn under(cr: &cairo::Context, set: &Typeset, sheet: &Sheet, page: &[Placed]) {
    let ink = &set.ink;
    // Each paragraph's part on the page, as the decorations read a line: its room above where it
    // starts there, unless a page's top dropped it, and its room below where it ends there.
    let mut lines: Vec<Line> = Vec::new();
    // Each piece's paragraph, top and bottom, and where its tint starts and ends.
    let mut pieces: Vec<(usize, f64, f64, f64, f64)> = Vec::new();
    for (i, at) in page.iter().enumerate() {
        let (p, first, last) = ends(set, at);
        let laid = &set.paras[p];
        let dropped = first && at.y == 0.0 && i == 0;
        let above = if first && !dropped { laid.above } else { 0.0 };
        let below = if last { laid.below } else { 0.0 };
        let (top, bottom) = (at.y - above, at.y + height(set, at) + below);
        let mut decor = laid.para.decor;
        decor.fence_top &= first && !dropped;
        decor.fence_bottom &= last;
        decor.callout_end &= last;
        decor.gap &= last;
        // A code block's box holds PAD above its text where the page's top took its room.
        let top = match first && dropped && laid.para.decor.fence_top {
            true => top - PAD,
            false => top,
        };
        // An output's tint holds TINT above its text and below, the room around it outside.
        let (tint_top, tint_bottom) = match tinted(set, p) {
            true => {
                let opens =
                    first && !(p > 0 && tinted(set, p - 1) && !set.paras[p - 1].para.decor.gap);
                let closes = last && (laid.para.decor.gap || !tinted(set, p + 1));
                let pad = |on: bool| if on { TINT.1 } else { 0.0 };
                (at.y - pad(opens), at.y + height(set, at) + pad(closes))
            }
            false => (top, bottom),
        };
        match pieces.last_mut() {
            Some(piece) if piece.0 == p => {
                piece.2 = bottom;
                piece.4 = tint_bottom;
                if let Some(line) = lines.last_mut() {
                    line.height = bottom - line.y;
                    line.fence_bottom = decor.fence_bottom;
                    line.callout_end = decor.callout_end;
                    line.gap = decor.gap;
                }
            }
            _ => {
                pieces.push((p, top, bottom, tint_top, tint_bottom));
                lines.push(Line {
                    y: top,
                    height: bottom - top,
                    ..decor
                });
            }
        }
    }
    let (Some(first), Some(last)) = (page.first(), page.last()) else {
        return;
    };
    // Whether the page starts inside a box the page before held, or ends inside one the next
    // holds: its corners there are square.
    let (p0, first0, _) = ends(set, first);
    let (pn, _, lastn) = ends(set, last);
    let from_before = (!first0 && set.paras[p0].para.decor.kind.is_some())
        || (p0 > 0 && first0 && runs_on(set, p0 - 1, p0));
    let to_after =
        (!lastn && set.paras[pn].para.decor.kind.is_some()) || (lastn && runs_on(set, pn, pn + 1));
    let found = boxes(lines, ink.room);
    let (top, bottom) = (
        pieces.first().map_or(0.0, |p| p.1),
        pieces.last().map_or(0.0, |p| p.2),
    );
    let (left, right) = (0.0, sheet.width);
    for (kind, y0, y1) in found {
        let cut_top = from_before && y0 <= top + 0.5;
        let cut_bottom = to_after && y1 >= bottom - 0.5;
        let corner = |round: bool, cut: bool| if round && !cut { ROUND } else { 0.0 };
        let h = y1 - y0;
        match kind {
            Boxed::Code => {
                source(cr, &ink.surface);
                let (t, b) = (corner(true, cut_top), corner(true, cut_bottom));
                rounded(cr, (left, y0, right - left, h), [t, t, b, b]);
                let _ = cr.fill();
            }
            Boxed::Quote => {
                source(cr, &ink.accent);
                cr.rectangle(left, y0, BAR, h);
                let _ = cr.fill();
            }
            Boxed::Callout => {
                source(cr, &ink.surface);
                let (t, b) = (corner(true, cut_top), corner(true, cut_bottom));
                rounded(cr, (left, y0, right - left, h), [0.0, t, b, 0.0]);
                let _ = cr.fill();
                source(cr, &ink.accent);
                cr.rectangle(left, y0, BAR, h);
                let _ = cr.fill();
            }
            Boxed::Rule => {
                source(cr, &ink.line);
                cr.rectangle(left, (y0 + h / 2.0).round(), right - left, 1.0);
                let _ = cr.fill();
            }
        }
    }
    // A paragraph's background over its line from its margin, as GTK paints it; an output's
    // from TINT before its text.
    for (p, _, _, y0, y1) in pieces {
        let laid = &set.paras[p];
        if let Some(tint) = laid.background {
            let x = if tinted(set, p) {
                laid.x - TINT.0
            } else {
                laid.x
            };
            source(cr, &tint);
            cr.rectangle(x, y0, sheet.width - x, y1 - y0);
            let _ = cr.fill();
        }
    }
}

/// Whether paragraph `p` is a notebook output's tinted line, stderr's or a traceback's.
fn tinted(set: &Typeset, p: usize) -> bool {
    set.paras
        .get(p)
        .is_some_and(|laid| laid.para.kind == Kind::Output && laid.background.is_some())
}

/// Line `l` of paragraph `p`, its top at `y`: its text, its objects, its links and its anchors.
fn line(cr: &cairo::Context, set: &Typeset, p: usize, l: usize, y: f64) {
    let laid = &set.paras[p];
    let line = laid.lines[l];
    // The layout's top on the page, from which its parts are placed.
    let (x0, y0) = (laid.x, y - line.top);
    if let Some(text) = laid.layout.line_readonly(l as i32) {
        source(cr, &set.ink.fg);
        cr.move_to(x0 + line.x, y0 + line.baseline);
        pangocairo::functions::show_layout_line(cr, &text);
    }
    for (object, place) in laid.para.objects.iter().zip(&laid.places) {
        if place.0 == l {
            let (_, x, top, w, h) = *place;
            embedded(cr, &object.draw, (x0 + x, y0 + top, w, h), &set.ink);
        }
    }
    let s = f64::from(pango::SCALE);
    if let Some(text) = laid.layout.line_readonly(l as i32) {
        let (start, len) = (text.start_index() as usize, text.length() as usize);
        for (range, target) in &laid.para.links {
            let (from, to) = (range.start.max(start), range.end.min(start + len));
            if from >= to {
                continue;
            }
            let ranges = text.x_ranges(from as i32, to as i32);
            let rects: Vec<_> = (ranges.chunks(2))
                .map(|r| {
                    let (a, b) = (f64::from(r[0]) / s, f64::from(r[1]) / s);
                    (x0 + a, y, b - a, line.height)
                })
                .collect();
            link(cr, set, &rects, target);
        }
        // On the line its byte starts, the last line's end its own.
        let last = l + 1 == laid.lines.len();
        for &(at, n) in set.owned.get(&p).into_iter().flatten() {
            if at >= start && (at < start + len || last) {
                destination(cr, n, (x0, y));
            }
        }
    }
}

/// `(x, y, w, h)` of user space in the PDF's points, where cairo takes a link's rectangle and a
/// destination's place whatever the transformation.
fn device(cr: &cairo::Context, (x, y, w, h): (f64, f64, f64, f64)) -> (f64, f64, f64, f64) {
    let (x0, y0) = cr.user_to_device(x, y);
    let (x1, y1) = cr.user_to_device(x + w, y + h);
    (x0.min(x1), y0.min(y1), (x1 - x0).abs(), (y1 - y0).abs())
}

/// A link over `rects` to `target`; one to an anchor the page does not have is left out.
fn link(cr: &cairo::Context, set: &Typeset, rects: &[(f64, f64, f64, f64)], target: &Target) {
    let to = match target {
        Target::Uri(uri) => format!("uri={}", quoted(&ascii_uri(uri))),
        Target::Anchor(name) => match set.dests.get(name) {
            Some(&n) => format!("dest={}", quoted(&dest_name(n))),
            None => return,
        },
    };
    if rects.is_empty() {
        return;
    }
    let rects: Vec<_> = rects.iter().map(|r| device(cr, *r)).collect();
    cr.tag_begin(cairo::CAIRO_TAG_LINK, &link_attrs(&rects, &to));
    cr.tag_end(cairo::CAIRO_TAG_LINK);
}

fn destination(cr: &cairo::Context, n: usize, (x, y): (f64, f64)) {
    let (x, y, _, _) = device(cr, (x, y, 0.0, 0.0));
    cr.tag_begin(cairo::CAIRO_TAG_DEST, &dest_attrs(&dest_name(n), (x, y)));
    cr.tag_end(cairo::CAIRO_TAG_DEST);
}

/// Row `r` of paragraph `p`'s table `t` placed `at`: its rules and its cells' text and links.
fn row(
    cr: &cairo::Context,
    set: &Typeset,
    p: usize,
    t: usize,
    r: usize,
    at: &Placed,
    page: &[Placed],
) {
    let (laid, table) = (&set.paras[p], &set.tables[t]);
    let row = &table.rows[r];
    let scale = table.scale;
    let _ = cr.save();
    cr.translate(laid.x, at.y);
    cr.scale(scale, scale);
    let wide = RULE + table.widths.iter().sum::<f64>();
    let rule = set.ink.fg.with_alpha(set.ink.fg.alpha() * 0.15);
    source(cr, &rule);
    // The table's top over the first of its rows on the page, and its left beside each row.
    let first = page
        .iter()
        .find(|q| q.group == at.group)
        .is_some_and(|q| q.unit == at.unit && q.again == at.again);
    if first {
        cr.rectangle(0.0, -RULE, wide, RULE);
    }
    cr.rectangle(0.0, 0.0, RULE, row.height);
    let mut x = RULE;
    for w in table.widths.iter().take(row.cells.len()) {
        cr.rectangle(x + w - RULE, 0.0, RULE, row.height);
        cr.rectangle(x, row.height - RULE, *w, RULE);
        x += w;
    }
    let _ = cr.fill();
    let s = f64::from(pango::SCALE);
    let mut x = RULE;
    let mut rects = Vec::new();
    for (cell, w) in row.cells.iter().zip(&table.widths) {
        let (cx, cy) = (x + table::inset(), cell.top);
        source(cr, &set.ink.fg);
        cr.move_to(cx, cy);
        pangocairo::functions::show_layout(cr, &cell.layout);
        for (range, target) in &cell.links {
            let mut iter = cell.layout.iter();
            loop {
                if let Some(text) = iter.line_readonly() {
                    let (start, len) = (text.start_index() as usize, text.length() as usize);
                    let (from, to) = (range.start.max(start), range.end.min(start + len));
                    let (top, bottom) = iter.line_yrange();
                    if from < to {
                        for r in text.x_ranges(from as i32, to as i32).chunks(2) {
                            let (a, b) = (f64::from(r[0]) / s, f64::from(r[1]) / s);
                            let y = f64::from(top) / s;
                            let h = f64::from(bottom - top) / s;
                            let rect = (cx + a, cy + y, b - a, h);
                            rects.push((rect, target.clone()));
                        }
                    }
                }
                if !iter.next_line() {
                    break;
                }
            }
        }
        x += w;
    }
    for (rect, target) in rects {
        link(cr, set, &[rect], &target);
    }
    let _ = cr.restore();
}

/// An object drawn into `(x, y, w, h)`.
fn embedded(cr: &cairo::Context, draw: &Draw, (x, y, w, h): (f64, f64, f64, f64), ink: &Ink) {
    let _ = cr.save();
    match draw {
        Draw::Figure(Drawing::Raster(texture)) => {
            crate::diagram::paint::own_pixels(cr, texture, &Rect::new(x, y, w, h), None);
        }
        Draw::Figure(Drawing::Svg(text)) => vectors(cr, text, (x, y, w, h)),
        Draw::Figure(Drawing::Diagram(drawn)) => diagram(cr, drawn, (x, y, w, h)),
        Draw::Figure(Drawing::Missing) => {}
        Draw::Icon(name) => icon(cr, name, (x, y, w, h), &ink.accent),
        // At its own size, scaled to its place: a formula draws its layout whatever it is given.
        Draw::Paintable(paintable) => {
            let own = (paintable.intrinsic_width(), paintable.intrinsic_height());
            let own = (f64::from(own.0.max(1)), f64::from(own.1.max(1)));
            let snapshot = gtk::Snapshot::new();
            paintable.snapshot(&snapshot, own.0, own.1);
            if let Some(node) = snapshot.to_node() {
                // A text node draws its glyphs from cairo's current point, which the line's text
                // left at the line's start (`pango_cairo_show_glyph_string`): none, they start
                // from the node's own origin.
                cr.new_path();
                cr.translate(x, y);
                cr.scale(w / own.0, h / own.1);
                node.draw(cr);
            }
        }
        Draw::Table(_) => {}
    }
    let _ = cr.restore();
}

fn diagram(cr: &cairo::Context, drawn: &Drawn, (x, y, w, _): (f64, f64, f64, f64)) {
    cr.translate(x, y);
    if let Err(e) = drawn.paint(cr, w / drawn.area.w.max(1.0)) {
        tracing::warn!("paper: a diagram not drawn: {e}");
    }
}

/// An SVG's text drawn as vectors into `(x, y, w, h)`.
fn vectors(cr: &cairo::Context, text: &glib::Bytes, (x, y, w, h): (f64, f64, f64, f64)) {
    let Ok(handle) = librsvg_rebind::Handle::from_data(text) else {
        return;
    };
    let viewport = librsvg_rebind::Rectangle::new(x, y, w, h);
    if let Err(e) = handle.render_document(cr, &viewport) {
        tracing::debug!("paper: librsvg drew no picture: {e}");
    }
}

/// A callout's icon, its theme's SVG drawn as vectors, as a mask in the accent.
fn icon(cr: &cairo::Context, name: &str, rect: (f64, f64, f64, f64), accent: &gdk::RGBA) {
    let Some(display) = gdk::Display::default() else {
        return;
    };
    let flags = gtk::IconLookupFlags::empty();
    let theme = gtk::IconTheme::for_display(&display);
    let found = theme.lookup_icon(name, &[], 16, 1, gtk::TextDirection::None, flags);
    let Some((svg, _)) = found
        .file()
        .and_then(|f| f.load_contents(gtk::gio::Cancellable::NONE).ok())
    else {
        return;
    };
    cr.push_group();
    vectors(cr, &glib::Bytes::from_owned(svg), rect);
    let Ok(mask) = cr.pop_group() else {
        return;
    };
    source(cr, accent);
    let _ = cr.mask(&mask);
}

//! What the paper drill holds a note's PDF to (`bench::paper`): what the typesetter and the
//! paginator made of the note, read back against what pdfium reads of the file.

use super::paginate::{Keep, Placed};
use super::{Note, Refer, Sheet, Typeset, Wiring, outline_parents, paginate, title, typeset};
use crate::preview::{Kind, Target};
use crate::work::Slices;
use gtk::prelude::*;

pub(crate) struct Record {
    pub pages: usize,
    /// Every paragraph's text and every table cell's, in order, objects left out.
    pub text: String,
    /// The links drawn, a tag a line: out of the vault, and to an anchor on the page.
    pub links: (usize, usize),
    /// The page each link to an anchor leads to, from the first.
    pub landing: Vec<usize>,
    /// Each heading's depth in the outline, its title and the page its first line is on.
    pub headings: Vec<(usize, String, usize)>,
    /// Each place a rule of the paginator's was broken.
    pub broken: Vec<String>,
    /// Each tag of the sheet that sets what the typesetter does not read, and what.
    pub unread: Vec<String>,
    pub title: String,
    /// The text's box on a page, in points from its top-left.
    pub content: (f64, f64, f64, f64),
    /// How long the sheet took to write, its lines to lay out, and its pages to draw and write
    /// out, in ms.
    pub took: (f64, f64, f64),
}

/// `note`'s PDF, as [`super::pdf`] writes it, and its record.
pub(crate) async fn recorded(
    note: Note<'_>,
    wiring: &Wiring,
    font: Option<&str>,
    setup: &gtk::PageSetup,
) -> Result<(Vec<u8>, Record), String> {
    let slices = Slices::new();
    let sheet = Sheet::of(setup);
    let set = typeset(&note, wiring, font, &sheet, &slices).await?;
    let pages = paginate::paginate(&set.groups, sheet.height);
    let title = title(&note).await;
    let started = std::time::Instant::now();
    let bytes = super::write(&set, &pages, &sheet, &title, &slices, |_, _| {}).await?;
    let drawn = started.elapsed().as_secs_f64() * 1e3;
    let mut record = record(&set, &pages, &sheet, title);
    record.took.2 = drawn;
    Ok((bytes, record))
}

fn record(set: &Typeset, pages: &[Vec<Placed>], sheet: &Sheet, title: String) -> Record {
    let mut text = Vec::new();
    let mut table = 0;
    for laid in &set.paras {
        match laid.para.kind {
            Kind::Table(_) => {
                for row in &set.tables[table].rows {
                    text.extend(row.cells.iter().map(|c| c.layout.text().to_string()));
                }
                table += 1;
            }
            _ => text.push(laid.para.text.replace('\u{fffc}', " ")),
        }
    }
    // Where each unit went, by its group and index, and each line's unit.
    let mut page_of = std::collections::HashMap::new();
    for (n, page) in pages.iter().enumerate() {
        for at in page.iter().filter(|a| !a.again) {
            page_of.entry((at.group, at.unit)).or_insert(n);
        }
    }
    let mut unit_of = std::collections::HashMap::new();
    for (g, refers) in set.units.iter().enumerate() {
        for (u, refer) in refers.iter().enumerate() {
            if let Refer::Line(p, l) = refer {
                unit_of.insert((*p, *l), (g, u));
            }
        }
    }
    // The page each destination is drawn on: its byte's line's.
    let mut dest_page = std::collections::HashMap::new();
    for (&p, owned) in &set.owned {
        let laid = &set.paras[p];
        for &(at, n) in owned {
            let (line, _) = laid.layout.index_to_line_x(at as i32, false);
            let line = (line.max(0) as usize).min(laid.lines.len().saturating_sub(1));
            if let Some(page) = unit_of.get(&(p, line)).and_then(|u| page_of.get(u)) {
                dest_page.insert(n, *page);
            }
        }
    }
    let (mut links, mut landing) = ((0, 0), Vec::new());
    let mut count = |target: &Target| match target {
        Target::Uri(_) => links.0 += 1,
        Target::Anchor(name) => {
            if let Some(n) = set.dests.get(name) {
                links.1 += 1;
                landing.extend(dest_page.get(n));
            }
        }
    };
    for laid in &set.paras {
        for (range, target) in &laid.para.links {
            let mut iter = laid.layout.iter();
            loop {
                if let Some(line) = iter.line_readonly() {
                    let start = line.start_index() as usize;
                    let end = start + line.length() as usize;
                    if range.start.max(start) < range.end.min(end) {
                        count(target);
                    }
                }
                if !iter.next_line() {
                    break;
                }
            }
        }
    }
    for table in &set.tables {
        for row in &table.rows {
            for cell in &row.cells {
                for (range, target) in &cell.links {
                    let mut iter = cell.layout.iter();
                    loop {
                        if let Some(line) = iter.line_readonly() {
                            let start = line.start_index() as usize;
                            let end = start + line.length() as usize;
                            if range.start.max(start) < range.end.min(end) {
                                count(target);
                            }
                        }
                        if !iter.next_line() {
                            break;
                        }
                    }
                }
            }
        }
    }
    landing.sort_unstable();
    let mut headings = Vec::new();
    for (g, refers) in set.units.iter().enumerate() {
        if let Some(Refer::Line(p, 0)) = refers.first()
            && let Kind::Heading(level) = set.paras[*p].para.kind
        {
            let title = set.paras[*p]
                .para
                .text
                .replace(['\u{fffc}', '\u{2028}'], " ");
            headings.push((level, title.trim().to_string(), page_of[&(g, 0)]));
        }
    }
    let levels: Vec<usize> = headings.iter().map(|h| h.0).collect();
    let parents = outline_parents(&levels);
    let depth = |mut i: usize| {
        let mut d = 0;
        while let Some(p) = parents[i] {
            d += 1;
            i = p;
        }
        d
    };
    let headings = (0..headings.len())
        .map(|i| (depth(i), headings[i].1.clone(), headings[i].2))
        .collect();
    let mut broken = Vec::new();
    for (n, page) in pages.iter().enumerate().take(pages.len().saturating_sub(1)) {
        let Some(last) = page.last() else { continue };
        let group = &set.groups[last.group];
        let next = set.groups.get(last.group + 1);
        let pair = group.units.iter().map(|u| u.height).sum::<f64>()
            + next.and_then(|g| g.units.first()).map_or(0.0, |u| u.height);
        if group.keep == Keep::Next && pair <= sheet.height {
            broken.push(format!("page {} ends with a heading", n + 1));
        }
        if last.unit < group.head && !last.again && group.units.len() > group.head {
            broken.push(format!("page {} ends with a table's head", n + 1));
        }
    }
    for (g, group) in set.groups.iter().enumerate() {
        let total: f64 = group.units.iter().map(|u| u.height).sum();
        let first = page_of.get(&(g, 0));
        let last = page_of.get(&(g, group.units.len().saturating_sub(1)));
        if group.keep == Keep::Whole && total <= sheet.height && first != last {
            broken.push(format!("group {g} cut though it fits a page"));
        }
    }
    let p = super::PDF_POINT;
    Record {
        pages: pages.len(),
        text: text.join("\n"),
        links,
        landing,
        headings,
        broken,
        unread: set.unread.clone(),
        title,
        content: (
            sheet.margin.0 * p,
            sheet.margin.1 * p,
            sheet.width * p,
            sheet.height * p,
        ),
        took: (set.took.0, set.took.1, 0.0),
    }
}

/// Each tag of `buffer` that sets what the typesetter does not read, and what.
pub(super) fn unread(buffer: &gtk::TextBuffer) -> Vec<String> {
    let mut out = Vec::new();
    buffer.tag_table().foreach(|tag| {
        let unread = super::typeset::unread(tag);
        if !unread.is_empty() {
            let name = tag
                .name()
                .map_or_else(|| "?".to_string(), |n| n.to_string());
            out.push(format!("{name}: {}", unread.join(", ")));
        }
    });
    out
}

//! Three-column Git conflict resolution with the editable file between read-only sides.
//!
//! Each side selects Current, Base or Incoming and highlights differences from the file.
//! Connector bands carry [`Conflicts::accept`] buttons. [`diff::align3`] and [`Columns`]
//! provide shared scrolling, aligned padding, hidden unchanged runs and stable reading positions.

use accent_core::conflict::{self, Take};
use accent_core::diff::{self, DiffLine, Op};
use adw::prelude::*;
use gtk::glib;
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::{Rc, Weak};

use super::columns::{Columns, Rows};
use super::links::run_of;
use super::{CONTEXT, Pane, TAG_GAP, install_tags, line_starts, normalise};
use crate::conflict::Conflicts;
use crate::editor;

/// A side column's lines that differ from the file, in the tint of the stage it shows.
const TAG_SIDE: &str = "merge-side";

/// What a side column can show: git's stages `:1`, `:2` and `:3`, by index.
pub const BASE: usize = 0;
pub const CURRENT: usize = 1;
pub const INCOMING: usize = 2;

/// The editor's column, between the two sides.
const MID: usize = 1;

pub struct Merge {
    weak: Weak<Merge>,
    columns: Rc<Columns>,
    /// The three stages' texts, [`BASE`], [`CURRENT`], [`INCOMING`].
    stages: [String; 3],
    /// The stage each side column shows, left and right.
    shown: [Cell<usize>; 2],
    /// The title row's choice of stage, left and right.
    pickers: [gtk::DropDown; 2],
    /// Mark Resolved, in the middle column's title row beside Show All Unchanged Lines.
    resolved: gtk::Button,
    /// The tab's conflict blocks, which the arrows resolve.
    conflicts: Rc<Conflicts>,
    handlers: RefCell<Vec<(glib::Object, glib::SignalHandlerId)>>,
}

impl Merge {
    /// Build read-only `left`/`right` from `CURRENT`/`INCOMING`, with `mid` as
    /// the editor and `titles` in stage pickers. Hide the editor's normal
    /// conflict band while the merge presents `conflicts`.
    pub fn new(
        [left, mid, right]: [Pane; 3],
        stages: [String; 3],
        titles: [String; 3],
        conflicts: Rc<Conflicts>,
    ) -> Rc<Self> {
        for pane in [&left, &mid, &right] {
            install_tags(&pane.buffer);
        }
        for pane in [&left, &right] {
            let table = pane.buffer.tag_table();
            if table.lookup(TAG_SIDE).is_none() {
                table.add(&gtk::TextTag::new(Some(TAG_SIDE)));
            }
        }
        // The title of each side column is its choice of stage.
        let titles: Vec<&str> = titles.iter().map(String::as_str).collect();
        let pickers = [(&left, CURRENT), (&right, INCOMING)].map(|(pane, stage)| {
            let picker = gtk::DropDown::from_strings(&titles);
            picker.set_selected(stage as u32);
            picker.add_css_class("flat");
            picker.set_hexpand(true);
            picker.set_halign(gtk::Align::Start);
            if let Some(label) = pane.header.first_child() {
                label.set_visible(false);
            }
            pane.header.prepend(&picker);
            picker
        });
        let resolved = gtk::Button::builder()
            .icon_name("object-select-symbolic")
            .tooltip_text("Mark Resolved")
            .css_classes(["flat", "chrome-fade"])
            .focus_on_click(false)
            .build();
        // Ahead of the columns, which put Show All Unchanged Lines before it.
        mid.header
            .insert_child_after(&resolved, mid.header.first_child().as_ref());

        let this = Rc::new_cyclic(|weak| Merge {
            weak: weak.clone(),
            columns: Columns::new(
                vec![left, mid, right],
                Some(MID),
                weak,
                Merge::restyle,
                Merge::refresh,
            ),
            stages,
            shown: [Cell::new(CURRENT), Cell::new(INCOMING)],
            pickers,
            resolved,
            conflicts,
            handlers: RefCell::default(),
        });

        let weak = this.weak.clone();
        // A find step into a run hidden in a side column opens it as one in the file does.
        for column in [0, 2] {
            let w = weak.clone();
            super::find_opens(&this.columns.panes[column], move |offset| {
                w.upgrade()
                    .is_some_and(|m| m.open_hiding_at(column, offset))
            });
        }
        let connect = |object: glib::Object, id: glib::SignalHandlerId| {
            this.handlers.borrow_mut().push((object, id));
        };
        // A button on a block's band takes the side of the column whose half it is in, the
        // file's taking both.
        let w = weak.clone();
        this.columns.links.set_act(Rc::new(move |strip, i, half| {
            if let Some(m) = w.upgrade() {
                m.accept(i, strip + half);
            }
        }));
        for (side, picker) in this.pickers.iter().enumerate() {
            let w = weak.clone();
            let id = picker.connect_selected_notify(move |picker| {
                if let Some(m) = w.upgrade() {
                    m.show_stage(side, picker.selected() as usize);
                }
            });
            connect(picker.clone().upcast(), id);
        }
        this.lay(true);
        this
    }

    pub fn widget(&self) -> &gtk::Widget {
        self.columns.widget()
    }

    pub fn controls(&self) -> Vec<gtk::Widget> {
        self.columns.controls()
    }

    fn pane(&self, column: usize) -> &Pane {
        &self.columns.panes[column]
    }

    /// Re-read the file and lay the columns over it again: on every edit of the middle column.
    pub fn refresh(&self) {
        self.lay(false);
    }

    /// Run `f` on Mark Resolved in the title row.
    pub fn connect_resolved(&self, f: impl Fn() + 'static) {
        self.resolved.connect_clicked(move |_| f());
    }

    /// Run `f` whenever the rows have been laid again, and once now: see `Compare::on_laid`.
    pub fn on_laid(&self, f: impl Fn() + 'static) {
        self.columns.on_laid(f);
    }

    /// Show `stage` in side column `side` (0 left, 1 right), its line at the top kept there.
    pub fn show_stage(&self, side: usize, stage: usize) {
        let Some(text) = self.stages.get(stage).map(|text| normalise(text)) else {
            return;
        };
        self.shown[side].set(stage);
        self.pickers[side].set_selected(stage as u32);
        let column = side * 2;
        if self.columns.text(column) == text {
            return;
        }
        if !self.columns.opening() {
            let top = self.columns.top_line(MID);
            self.columns.keep.set(top);
        }
        // The runs the reader opened are keyed by the left column's lines, which are others now.
        if side == 0 {
            self.columns.opened.borrow_mut().clear();
        }
        let pane = self.pane(column);
        pane.buffer.set_text(&text);
        editor::style_companion(pane.flavour, &pane.buffer, &pane.view);
        self.restyle();
        self.refresh();
    }

    /// Accept the stage shown by `column` for conflict `i`, or both sides
    /// from a middle-column button.
    fn accept(&self, i: usize, column: usize) {
        let take = match column {
            MID => Take::Both,
            _ => match self.shown[column / 2].get() {
                CURRENT => Take::Current,
                INCOMING => Take::Incoming,
                _ => return,
            },
        };
        self.conflicts.accept(i, take);
    }

    /// Reveal the run hiding middle-column `offset` and report whether one
    /// opened ([`super::Compare::open_hiding`]).
    pub fn open_hiding(&self, offset: i32) -> bool {
        self.open_hiding_at(MID, offset)
    }

    /// The same for `offset` in column `column`.
    fn open_hiding_at(&self, column: usize, offset: i32) -> bool {
        let Some(key) = self.columns.run_at(column, offset) else {
            return false;
        };
        self.columns.open_run(key);
        true
    }

    /// Diff side stages against the file and align rows. When `opening`,
    /// jump to the first conflict or, without conflicts, the first change.
    fn lay(&self, opening: bool) {
        let texts = [0, 1, 2].map(|c| self.columns.text(c));
        let three = diff::align3(&texts[0], &texts[1], &texts[2]);
        let starts = texts.each_ref().map(|text| line_starts(text));
        for (c, pane) in self.columns.panes.iter().enumerate() {
            let (start, end) = pane.buffer.bounds();
            pane.buffer.remove_tag_by_name(TAG_GAP, &start, &end);
            if c != MID {
                pane.buffer.remove_tag_by_name(TAG_SIDE, &start, &end);
            }
        }
        let tint = |c: usize, n: usize| {
            let buffer = &self.pane(c).buffer;
            let at = |offset| buffer.iter_at_offset(offset);
            buffer.apply_tag_by_name(TAG_SIDE, &at(starts[c][n - 1]), &at(starts[c][n]));
        };
        // A side's line that is not the file's.
        for (c, side) in [(0, &three.left), (2, &three.right)] {
            for line in side.iter().filter(|line| line.op == Op::Delete) {
                if let Some(n) = line.old_line {
                    tint(c, n);
                }
            }
        }

        // The rows, and where each block's `<<<<<<<` line is among them. A side's lines beside a
        // block are tinted too, where they are the file's: the block reads across all three
        // columns until it is taken.
        let number = |lines: &[DiffLine], i: Option<usize>| i.and_then(|i| lines[i].old_line);
        let blocks = conflict::blocks(&texts[MID]);
        let line_at = |byte: usize| {
            let at = texts[MID][..byte].chars().count() as i32;
            starts[MID][..starts[MID].len() - 1].partition_point(|&s| s <= at)
        };
        let block_lines: Vec<(usize, usize)> = blocks
            .iter()
            .map(|block| (line_at(block.range.start), line_at(block.theirs.end)))
            .collect();
        let (mut lines, mut changed, mut block_rows) = (Vec::new(), Vec::new(), Vec::new());
        // Per side, whether the row is one the side and the file differ in, a block's included:
        // what the connectors between them are drawn over.
        let mut differ: [Vec<bool>; 2] = Default::default();
        let same =
            |lines: &[DiffLine], i: Option<usize>| i.is_some_and(|i| lines[i].op == Op::Equal);
        // The `>>>>>>>` line of the block the rows are in.
        let mut inside = None;
        for (row, differs) in three.rows.iter().zip(three.changed()) {
            if let Some(&(_, end)) = block_lines
                .iter()
                .find(|(start, _)| row.mid == Some(*start))
            {
                block_rows.push(lines.len());
                inside = Some(end);
            }
            let line = [
                number(&three.left, row.left),
                row.mid,
                number(&three.right, row.right),
            ];
            if inside.is_some() {
                for c in [0, 2] {
                    if let Some(n) = line[c] {
                        tint(c, n);
                    }
                }
            }
            for (d, (side, i)) in differ
                .iter_mut()
                .zip([(&three.left, row.left), (&three.right, row.right)])
            {
                let any = i.is_some() || row.mid.is_some();
                d.push(inside.is_some() || (any && !same(side, i)));
            }
            if row.mid.is_some() && row.mid == inside {
                inside = None;
            }
            lines.push(line);
            changed.push(differs);
        }

        if opening {
            let at = match blocks.first() {
                Some(block) => Some(texts[MID][..block.range.start].chars().count() as i32),
                None => diff::hunks_of(&changed)
                    .first()
                    .and_then(|hunk| lines[hunk.clone()].iter().find_map(|l| l[MID]))
                    .map(|n| starts[MID][n - 1]),
            };
            if let Some(at) = at {
                let buffer = &self.pane(MID).buffer;
                buffer.place_cursor(&buffer.iter_at_offset(at));
            }
        }
        let caret = {
            let buffer = &self.pane(MID).buffer;
            buffer.iter_at_mark(&buffer.get_insert()).offset()
        };

        let mut laid = Rows {
            lines: (0..3)
                .map(|c| lines.iter().map(|line| line[c]).collect())
                .collect(),
            starts: starts.into(),
            first: diff::hunks_of(&changed).first().map(|hunk| hunk.start),
            changed,
            hidden: Vec::new(),
        };

        // Unchanged runs, hidden in every column as a comparison hides them, keyed by their
        // first left-column line, which editing the middle column leaves be.
        let gaps = diff::gaps_of(&laid.changed, CONTEXT);
        self.columns.unfold.set_visible(!gaps.is_empty());
        for gap in gaps
            .into_iter()
            .filter(|_| !self.columns.unfold.is_active())
        {
            let key = lines[gap.start][0].unwrap_or(0);
            let last = lines[gap.end - 1][0].unwrap_or(0);
            if (self.columns.opened.borrow().iter()).any(|k| (key..=last).contains(k)) {
                continue;
            }
            let (from, to) = laid.span(MID, &gap);
            if caret >= from && caret < to {
                continue;
            }
            self.columns.hide(&laid, &gap);
            laid.hidden.push((gap, key));
        }

        // Each connector joins the rows of its run the side has lines in to those the file has,
        // a run cut where a block starts, so every block has a band of its own, which carries its
        // buttons.
        let cut = |run: &Range<usize>| {
            let mut from = run.start;
            let mut parts: Vec<Range<usize>> = (block_rows.iter())
                .filter(|&&r| run.start < r && r < run.end)
                .map(|&r| {
                    let part = from..r;
                    from = r;
                    part
                })
                .collect();
            parts.push(from..run.end);
            parts
        };
        let runs = [0, 1].map(|s| {
            let has = |k: usize, r: usize| lines[r][s + k].is_some();
            (diff::hunks_of(&differ[s]).iter().flat_map(cut))
                .map(|run| {
                    let block = block_rows.iter().position(|&r| r == run.start);
                    (run_of(&run, has), block)
                })
                .collect()
        });
        // In the left strip an arrow from the left column's half takes the stage that column
        // shows and + in the file's half takes both, in the right strip an arrow from the right
        // column's half takes the stage it shows; none from a column showing the base.
        let arrow = |side: usize, icon| {
            let label = match self.shown[side].get() {
                CURRENT => "Accept Current",
                INCOMING => "Accept Incoming",
                _ => return None,
            };
            Some((icon, label, label))
        };
        let both = (
            "list-add-symbolic",
            "Accept Both",
            "Accept Both: the current change, then the incoming one",
        );
        let links = &self.columns.links;
        links.set_buttons(0, [arrow(0, "go-next-symbolic"), Some(both)]);
        links.set_buttons(1, [None, arrow(1, "go-previous-symbolic")]);
        links.set_runs(runs.to_vec());
        self.columns.lay(laid);
    }

    /// Apply resolved-theme stage tints, matching middle-column conflict
    /// blocks (`conflict::tints`).
    pub fn restyle(&self) {
        let page = crate::highlight::page(adw::StyleManager::default().is_dark());
        for (side, column) in [0, 2].into_iter().enumerate() {
            let pane = self.pane(column);
            editor::restyle_companion(pane.flavour, &pane.buffer, &pane.view);
            let tints = crate::conflict::tints(pane.view.color(), page);
            let (tint, marker) = match self.shown[side].get() {
                CURRENT => tints[0],
                BASE => tints[1],
                _ => tints[2],
            };
            if let Some(tag) = pane.buffer.tag_table().lookup(TAG_SIDE) {
                tag.set_paragraph_background_rgba(Some(&tint));
            }
            self.columns.links.set_tints(side, [tint; 2], [marker; 2]);
        }
    }

    /// Put the editor's page on the side columns: see `Columns::follow_editor`.
    pub fn follow_editor(&self, refont: bool) {
        self.columns.follow_editor(refont);
    }

    /// The finder of this merge's column `view` is, if it is one.
    pub fn finder(&self, view: Option<&sourceview5::View>) -> Option<Rc<editor::Finder>> {
        self.columns.finder(view)
    }

    /// Everything off the columns: what leaving the merge view does before they part.
    pub fn leave(&self) {
        for pane in &self.columns.panes {
            let (start, end) = pane.buffer.bounds();
            pane.buffer.remove_tag_by_name(TAG_GAP, &start, &end);
        }
        self.columns.leave();
        for (object, id) in self.handlers.borrow_mut().drain(..) {
            object.disconnect(id);
        }
    }
}

// --- for the bench ------------------------------------------------------------------------

#[cfg(feature = "bench")]
impl Merge {
    /// Count rows outside the alignment grid; expected zero.
    pub fn misaligned(&self) -> usize {
        self.columns.misaligned()
    }

    pub fn settled(&self) -> bool {
        self.columns.settled()
    }

    /// (rows, conflict blocks, hidden runs, buttons laid) right now.
    pub fn counts(&self) -> (usize, usize, usize, usize) {
        let blocks = conflict::blocks(&self.columns.text(MID)).len();
        let rows = self.columns.rows.borrow();
        (
            rows.changed.len(),
            blocks,
            rows.hidden.len(),
            self.columns.buttons(),
        )
    }

    /// The shown strip buttons named `label`: see `Columns::strip_buttons`.
    pub fn strip_buttons(&self, label: &str) -> Vec<(i32, gtk::Button)> {
        self.columns.strip_buttons(label)
    }

    /// The strips as laid now: see `Columns::strip`.
    pub fn strip(&self) -> String {
        self.columns.strip()
    }

    /// Connector endpoints as `(top, bottom)` for each strip side in drawing
    /// pixels, plus count differing from GTK row positions. Expected zero,
    /// as with [`Merge::misaligned`] for rows.
    pub fn links(&self) -> (Vec<Vec<super::links::Ends>>, usize) {
        self.columns.links_check()
    }

    /// How wide each column and each strip between them is.
    pub fn widths(&self) -> (Vec<i32>, Vec<i32>) {
        self.columns.links.widths()
    }

    /// How many lines of each side column carry its tint.
    pub fn tinted(&self) -> [usize; 2] {
        [0, 2].map(|c| {
            let buffer = &self.pane(c).buffer;
            let tag = buffer.tag_table().lookup(TAG_SIDE);
            (0..buffer.line_count())
                .filter_map(|n| buffer.iter_at_line(n))
                .filter(|at| tag.as_ref().is_some_and(|tag| at.has_tag(tag)))
                .count()
        })
    }

    /// What each side column's title row says it shows.
    pub fn titles(&self) -> [String; 2] {
        self.pickers.each_ref().map(|picker| {
            picker
                .selected_item()
                .and_downcast::<gtk::StringObject>()
                .map(|s| s.string().to_string())
                .unwrap_or_default()
        })
    }

    /// The view of `column`, 0 to 2.
    pub fn view(&self, column: usize) -> gtk::TextView {
        self.columns.panes[column].view.clone().upcast()
    }

    pub fn unfold(&self) -> &gtk::ToggleButton {
        &self.columns.unfold
    }

    pub fn paned(&self) -> &gtk::Paned {
        &self.columns.paned
    }
}

//! Where each line goes on paper: a pure function of the heights the typesetter measured and the
//! rules a printout keeps (DESIGN.md, Preview), as a browser keeps the paper stylesheet's.
//!
//! A line is never cut, and the room above a page's first line is dropped. A heading or a caption
//! goes to the next page with what follows it rather than end a page. A group that has to stay
//! together where it can (a code block, a table, a conflict block) goes to the next page whole
//! when it fits on a page but not in what is left of this one; one taller than a page is cut
//! between its lines or rows, a table's head again at the top of each page it goes on to. A
//! paragraph leaves at least two lines at a page's foot and takes at least two to the next.

/// A line, or a table's row, by its height and the room above and below it, in pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Unit {
    pub above: f64,
    pub height: f64,
    pub below: f64,
}

/// What a group's lines keep to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Keep {
    /// A paragraph's lines, two at least at either side of a cut.
    #[default]
    Lines,
    /// All on one page where it fits one: a code block, a conflict block, a table.
    Whole,
    /// With the start of the next group: a heading, a caption.
    Next,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Group {
    pub units: Vec<Unit>,
    pub keep: Keep,
    /// How many of its first units each page it is cut onto starts with again: a table's head.
    pub head: usize,
}

/// A unit on a page: its group, its index there, the y of its top, and whether it is a table's
/// head again.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Placed {
    pub group: usize,
    pub unit: usize,
    pub y: f64,
    pub again: bool,
}

/// The lines at either side of a paragraph's cut, at least.
const LINES: usize = 2;

impl Group {
    fn total(&self) -> f64 {
        span(&self.units)
    }
}

/// How tall `units` are together, the room above the first and below the last left out.
fn span(units: &[Unit]) -> f64 {
    let inner: f64 = units.iter().map(|u| u.above + u.height + u.below).sum();
    inner - units.first().map_or(0.0, |u| u.above) - units.last().map_or(0.0, |u| u.below)
}

/// The pages `groups` go on, each `room` pixels tall, in order; one page for none.
pub(super) fn paginate(groups: &[Group], room: f64) -> Vec<Vec<Placed>> {
    let mut pages = Pages {
        room,
        done: Vec::new(),
        page: Vec::new(),
        y: 0.0,
        below: 0.0,
    };
    for (g, group) in groups.iter().enumerate() {
        let lead = lead(groups, g, room);
        // What has to go with this group's start does not fit what is left, but fits a page.
        if lead <= room && !pages.fits(lead, group.units.first()) {
            pages.turn();
        }
        let mut from = 0;
        while from < group.units.len() {
            let unit = &group.units[from];
            if pages.fits(unit.height, Some(unit)) || pages.page.is_empty() {
                pages.put(g, from, unit, false);
                from += 1;
                continue;
            }
            // Cut before `from`; a paragraph keeps its lines either side of the cut, unless it
            // is all the page holds.
            let wanted = match group.keep {
                Keep::Lines => lines_cut(group.units.len(), from),
                _ => from,
            };
            let mine = (pages.page.iter().rev())
                .take_while(|p| p.group == g && !p.again)
                .count();
            let back = match (from - wanted).min(mine) {
                back if back == pages.page.len() => 0,
                back => back,
            };
            pages.page.truncate(pages.page.len() - back);
            pages.turn();
            from -= back;
            // A table's head again, where it and the next row fit.
            let head = &group.units[..group.head.min(from)];
            let tall: f64 = head.iter().map(|u| u.height).sum();
            if !head.is_empty() && tall + group.units[from].height <= room {
                for (h, unit) in head.iter().enumerate() {
                    pages.put(g, h, unit, true);
                }
            }
        }
    }
    pages.turn();
    if pages.done.is_empty() {
        pages.done.push(Vec::new());
    }
    pages.done
}

/// Where a paragraph of `n` lines that does not fit past line `from` is cut: two lines at least
/// either side, all of it to the next page where that cannot be.
fn lines_cut(n: usize, from: usize) -> usize {
    let cut = from.min(n.saturating_sub(LINES));
    match cut >= LINES {
        true => cut,
        false => 0,
    }
}

/// How tall what goes with group `g`'s start is: a group kept whole, all of it where it fits a
/// page, else its head and the unit after it; a heading's, all of it and the lead of what follows;
/// a paragraph's first two lines.
fn lead(groups: &[Group], g: usize, room: f64) -> f64 {
    let group = &groups[g];
    let total = group.total();
    match group.keep {
        Keep::Whole if total <= room => total,
        Keep::Whole => span(&group.units[..(group.head + 1).min(group.units.len())]),
        Keep::Next => match groups.get(g + 1) {
            Some(next) => {
                let gap = group.units.last().map_or(0.0, |u| u.below)
                    + next.units.first().map_or(0.0, |u| u.above);
                total + gap + lead(groups, g + 1, room)
            }
            None => total,
        },
        Keep::Lines => span(&group.units[..LINES.min(group.units.len())]),
    }
}

struct Pages {
    room: f64,
    done: Vec<Vec<Placed>>,
    page: Vec<Placed>,
    /// Where the last unit on the page ends, and the room below it.
    y: f64,
    below: f64,
}

impl Pages {
    /// Whether `height` fits below what is on the page, after the room above `unit`, which a
    /// page's first unit drops.
    fn fits(&self, height: f64, unit: Option<&Unit>) -> bool {
        self.top(unit) + height <= self.room
    }

    fn top(&self, unit: Option<&Unit>) -> f64 {
        match self.page.is_empty() {
            true => 0.0,
            false => self.y + self.below.max(0.0) + unit.map_or(0.0, |u| u.above),
        }
    }

    fn put(&mut self, group: usize, i: usize, unit: &Unit, again: bool) {
        let y = self.top(Some(unit));
        self.page.push(Placed {
            group,
            unit: i,
            y,
            again,
        });
        self.y = y + unit.height;
        self.below = unit.below;
    }

    fn turn(&mut self) {
        if !self.page.is_empty() {
            self.done.push(std::mem::take(&mut self.page));
        }
        self.y = 0.0;
        self.below = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(n: usize, keep: Keep) -> Group {
        Group {
            units: vec![
                Unit {
                    above: 0.0,
                    height: 10.0,
                    below: 0.0,
                };
                n
            ],
            keep,
            head: 0,
        }
    }

    /// Each page as `group.unit` pairs, a head again marked `*`.
    fn shape(pages: &[Vec<Placed>]) -> Vec<Vec<String>> {
        let at = |p: &Placed| format!("{}.{}{}", p.group, p.unit, if p.again { "*" } else { "" });
        pages
            .iter()
            .map(|page| page.iter().map(at).collect())
            .collect()
    }

    #[test]
    fn an_empty_note_is_one_page() {
        assert_eq!(paginate(&[], 100.0), vec![Vec::new()]);
    }

    #[test]
    fn lines_fill_a_page_and_go_on_to_the_next() {
        let pages = paginate(&[lines(5, Keep::Lines)], 30.0);
        assert_eq!(
            shape(&pages),
            [vec!["0.0", "0.1", "0.2"], vec!["0.3", "0.4"]]
        );
        assert_eq!(pages[1][0].y, 0.0);
        assert_eq!(pages[0][2].y, 20.0);
    }

    /// The room above a page's first line is dropped, and room below a line that ends a page
    /// is not asked for.
    #[test]
    fn the_room_above_a_pages_first_line_is_dropped() {
        let mut gap = lines(1, Keep::Lines);
        gap.units[0].above = 15.0;
        gap.units[0].below = 50.0;
        let pages = paginate(&[lines(2, Keep::Lines), gap.clone(), gap], 30.0);
        assert_eq!(
            shape(&pages),
            [vec!["0.0", "0.1"], vec!["1.0"], vec!["2.0"]]
        );
        assert_eq!(pages[1][0].y, 0.0);
    }

    #[test]
    fn a_heading_never_ends_a_page() {
        let groups = [
            lines(2, Keep::Lines),
            lines(1, Keep::Next),
            lines(3, Keep::Lines),
        ];
        let pages = paginate(&groups, 40.0);
        assert_eq!(
            shape(&pages),
            [vec!["0.0", "0.1"], vec!["1.0", "2.0", "2.1", "2.2"]]
        );
    }

    /// A heading over a group kept whole goes with all of it where it fits a page.
    #[test]
    fn a_heading_goes_with_a_whole_group() {
        let groups = [
            lines(1, Keep::Lines),
            lines(1, Keep::Next),
            lines(3, Keep::Whole),
        ];
        let pages = paginate(&groups, 40.0);
        assert_eq!(
            shape(&pages),
            [vec!["0.0"], vec!["1.0", "2.0", "2.1", "2.2"]]
        );
    }

    #[test]
    fn a_group_that_fits_a_page_moves_whole() {
        let groups = [lines(2, Keep::Lines), lines(3, Keep::Whole)];
        let pages = paginate(&groups, 40.0);
        assert_eq!(
            shape(&pages),
            [vec!["0.0", "0.1"], vec!["1.0", "1.1", "1.2"]]
        );
    }

    /// A table taller than a page is cut between rows, its head on top of each page again.
    #[test]
    fn a_taller_table_is_cut_with_its_head_again() {
        let mut table = lines(6, Keep::Whole);
        table.head = 1;
        let pages = paginate(&[lines(1, Keep::Lines), table], 40.0);
        assert_eq!(
            shape(&pages),
            [
                vec!["0.0", "1.0", "1.1", "1.2"],
                vec!["1.0*", "1.3", "1.4", "1.5"]
            ]
        );
    }

    /// A taller table's head never ends a page alone: it goes on with the row after it.
    #[test]
    fn a_tables_head_goes_with_its_first_row() {
        let mut table = lines(6, Keep::Whole);
        table.head = 1;
        let pages = paginate(&[lines(3, Keep::Lines), table], 40.0);
        assert_eq!(
            shape(&pages),
            [
                vec!["0.0", "0.1", "0.2"],
                vec!["1.0", "1.1", "1.2", "1.3"],
                vec!["1.0*", "1.4", "1.5"]
            ]
        );
    }

    /// A code block taller than a page is cut between lines.
    #[test]
    fn a_taller_code_block_is_cut_between_lines() {
        let pages = paginate(&[lines(1, Keep::Lines), lines(5, Keep::Whole)], 30.0);
        assert_eq!(
            shape(&pages),
            [vec!["0.0", "1.0", "1.1"], vec!["1.2", "1.3", "1.4"]]
        );
    }

    /// A paragraph that is all its page holds is cut where it runs over, whatever its lines.
    #[test]
    fn a_paragraph_alone_on_its_page_is_cut_where_it_runs_over() {
        let pages = paginate(&[lines(3, Keep::Lines)], 20.0);
        assert_eq!(shape(&pages), [vec!["0.0", "0.1"], vec!["0.2"]]);
    }

    /// Two lines at least on either side of a paragraph's cut: an orphan goes on with the rest,
    /// a widow takes a line along.
    #[test]
    fn a_paragraph_keeps_two_lines_either_side() {
        let orphan = paginate(&[lines(3, Keep::Lines), lines(4, Keep::Lines)], 40.0);
        assert_eq!(
            shape(&orphan),
            [vec!["0.0", "0.1", "0.2"], vec!["1.0", "1.1", "1.2", "1.3"]]
        );
        let widow = paginate(&[lines(1, Keep::Lines), lines(4, Keep::Lines)], 40.0);
        assert_eq!(
            shape(&widow),
            [vec!["0.0", "1.0", "1.1"], vec!["1.2", "1.3"]]
        );
    }
}

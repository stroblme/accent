//! Show the window's most recently used tabs while Ctrl+Tab is held (DESIGN.md, Tabs).
//!
//! A card centred over the whole window at Go to File's size, dimmed behind it as a dialog dims
//! it. The switcher holds the chord's order and cursor, and the window supplies the tabs and their
//! details (`App::cycle_tab`). It never takes focus, so Tab and Ctrl release still reach the
//! window even from a shell.

use crate::widgets::{self, Debounce};
use crate::{palette, panes};
use adw::prelude::*;
use gtk::{gdk, gio, pango};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

/// How long the chord is held before the card shows: a quick flip to the last tab never shows it.
const DELAY: Duration = Duration::from_millis(200);
/// The most tabs the card lists at once; past that it scrolls to keep the highlighted one in it.
const ROWS: usize = 10;

/// One tab as the card lists it: the file lists' row, icon, name and folder.
pub struct Entry {
    pub icon: Option<gio::Icon>,
    pub name: String,
    pub folder: String,
    /// The pane it is in, named only where another row would read the same.
    pub pane: Option<String>,
}

pub struct Switcher {
    /// The order a held `Ctrl+Tab` walks, fixed at its first press, and how far it has walked;
    /// `None` with no chord in flight.
    cycle: RefCell<Option<(Vec<adw::TabPage>, usize)>>,
    list: gtk::ListBox,
    backdrop: gtk::Box,
    /// The entry the card's first row shows, where there are more than fit.
    first: Rc<Cell<usize>>,
    soon: Debounce,
}

impl Switcher {
    pub fn new() -> Switcher {
        // Takes the pointer, as a dialog's dimming does: a click beside the card ends the chord
        // where it started (`connect_dismiss`) rather than reaching the window behind.
        let backdrop = gtk::Box::builder()
            .hexpand(true)
            .vexpand(true)
            .visible(false)
            .css_classes(["accent-switcher-backdrop"])
            .build();
        // `.navigation-sidebar` is the palette's row; `.accent-switcher` a floating dialog's
        // surface (`build::install_chrome_css`). [`Switcher::attach`] places and sizes it.
        let list = gtk::ListBox::builder()
            .can_focus(false)
            .visible(false)
            .css_classes(["navigation-sidebar", "accent-switcher"])
            .build();
        Switcher {
            cycle: RefCell::new(None),
            list,
            backdrop,
            first: Rc::new(Cell::new(0)),
            soon: Debounce::new(DELAY),
        }
    }

    /// Lay the dimming and the card over `overlay`, the card centred at the size Go to File's
    /// dialog takes there ([`palette::size_in`]), or as small as its rows go where that is less.
    pub fn attach(&self, overlay: &gtk::Overlay) {
        overlay.add_overlay(&self.backdrop);
        overlay.add_overlay(&self.list);
        let card = self.list.downgrade();
        overlay.connect_get_child_position(move |overlay, child| {
            let card = card
                .upgrade()
                .filter(|card| child == card.upcast_ref::<gtk::Widget>())?;
            let (width, height) = palette::size_in(overlay.width(), overlay.height());
            let width = width.max(card.measure(gtk::Orientation::Horizontal, -1).0);
            let height = height.max(card.measure(gtk::Orientation::Vertical, width).0);
            Some(gdk::Rectangle::new(
                (overlay.width() - width) / 2,
                (overlay.height() - height) / 2,
                width,
                height,
            ))
        });
    }

    #[cfg(feature = "bench")]
    pub fn widget(&self) -> &gtk::Widget {
        self.list.upcast_ref()
    }

    /// One step of the chord, `forward` or back, through the tabs `order` lists, which only its
    /// first press asks for.
    pub fn step(&self, forward: bool, order: impl FnOnce() -> Vec<adw::TabPage>) {
        let mut cycle = self.cycle.borrow_mut();
        let (tabs, at) = cycle.get_or_insert_with(|| (order(), 0));
        *at = panes::cycle_to(tabs.len(), *at, forward);
    }

    /// The chord's tabs and how far it has walked, while one is in flight.
    pub fn walked(&self) -> Option<(Vec<adw::TabPage>, usize)> {
        self.cycle.borrow().clone()
    }

    /// Whether a chord is in flight.
    pub fn held(&self) -> bool {
        self.cycle.borrow().is_some()
    }

    /// Walk the chord to its `at`th tab, as a click on the card's row picks it.
    pub fn pick(&self, at: usize) {
        if let Some((_, walked)) = self.cycle.borrow_mut().as_mut() {
            *walked = at;
        }
    }

    /// End the chord: the card goes, and its tabs and how far it walked come back, if one was in
    /// flight.
    pub fn take(&self) -> Option<(Vec<adw::TabPage>, usize)> {
        self.hide();
        self.cycle.take()
    }

    /// Whether the card is up.
    pub fn shown(&self) -> bool {
        self.list.get_visible()
    }

    /// Run `show` once the chord has been held for [`DELAY`], unless that is already coming.
    pub fn soon(&self, show: impl FnOnce() + 'static) {
        self.soon.call_once(show);
    }

    /// List `entries` with the one at `at` highlighted, as many as the window has room for.
    pub fn show(&self, entries: &[Entry], at: usize) {
        let Some(probe) = entries.first() else {
            return self.hide();
        };
        let fresh = !self.shown();
        self.backdrop.set_visible(true);
        self.list.set_visible(true);
        self.list.remove_all();
        let fit = self.fit(probe);
        let from = if fresh { 0 } else { self.first.get() };
        let first = window(entries.len(), fit, at, from);
        self.first.set(first);
        for entry in entries.iter().skip(first).take(fit) {
            self.list.append(&row(entry));
        }
        let selected = i32::try_from(at - first).ok();
        self.list
            .select_row(selected.and_then(|i| self.list.row_at_index(i)).as_ref());
        if fresh {
            widgets::fade_in(&self.list);
        }
    }

    pub fn hide(&self) {
        self.soon.cancel();
        self.backdrop.set_visible(false);
        if self.shown() {
            self.list.set_visible(false);
            self.list.remove_all();
        }
    }

    /// Call `dismiss` on a click beside the card.
    pub fn connect_dismiss(&self, dismiss: impl Fn() + 'static) {
        let click = gtk::GestureClick::new();
        click.connect_pressed(move |_, _, _, _| dismiss());
        self.backdrop.add_controller(click);
    }

    /// Call `pick` with the entry a click on the card chose.
    pub fn connect_pick(&self, pick: impl Fn(usize) + 'static) {
        let first = self.first.clone();
        self.list.connect_row_activated(move |_, row| {
            if let Ok(i) = usize::try_from(row.index()) {
                pick(first.get() + i);
            }
        });
    }

    /// How many rows the card's height holds, at most [`ROWS`]: measured, the theme deciding how
    /// tall a row and the card's padding are. One at least, the highlighted one.
    fn fit(&self, probe: &Entry) -> usize {
        let room = self.list.parent().map_or(0, |window| {
            palette::size_in(window.width(), window.height()).1
        });
        let row = row(probe);
        self.list.append(&row);
        let (_, card, _, _) = self.list.measure(gtk::Orientation::Vertical, -1);
        let (_, step, _, _) = row.measure(gtk::Orientation::Vertical, -1);
        self.list.remove(&row);
        // Not laid out yet, which only a window that has never been drawn is.
        if room <= 0 || step <= 0 {
            return ROWS;
        }
        let more = usize::try_from((room - card) / step).unwrap_or(0);
        (1 + more).min(ROWS)
    }

    /// Whether the window behind the card is dimmed.
    #[cfg(feature = "bench")]
    pub fn dimmed(&self) -> bool {
        self.backdrop.is_visible()
    }

    /// The names on the card and which row is highlighted, for `ACCENT_BENCH_TABS=cycle:`.
    #[cfg(feature = "bench")]
    pub fn rows(&self) -> (Vec<String>, Option<usize>) {
        let mut names = Vec::new();
        let mut child = self.list.first_child();
        while let Some(row) = child.and_downcast::<gtk::ListBoxRow>() {
            let name = row
                .child()
                .and_then(|line| line.first_child())
                .and_then(|icon| icon.next_sibling())
                .and_downcast::<gtk::Label>();
            names.push(name.map(|n| n.text().to_string()).unwrap_or_default());
            child = row.next_sibling();
        }
        let at = self
            .list
            .selected_row()
            .and_then(|row| usize::try_from(row.index()).ok());
        (names, at)
    }

    /// Where the card's `i`th row is, in the coordinates of `to`, for a click at its middle.
    #[cfg(feature = "bench")]
    pub fn row_centre(&self, i: usize, to: &impl IsA<gtk::Widget>) -> Option<(f64, f64)> {
        let row = self.list.row_at_index(i32::try_from(i).ok()?)?;
        if row.width() == 0 {
            return None;
        }
        let at = row.compute_point(to, &gtk::graphene::Point::new(0.0, 0.0))?;
        Some((
            f64::from(at.x()) + f64::from(row.width()) / 2.0,
            f64::from(at.y()) + f64::from(row.height()) / 2.0,
        ))
    }
}

fn row(entry: &Entry) -> gtk::ListBoxRow {
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let icon = gtk::Image::new();
    if let Some(gicon) = &entry.icon {
        icon.set_from_gicon(gicon);
    }
    line.append(&icon);
    line.append(
        &gtk::Label::builder()
            .label(&entry.name)
            .xalign(0.0)
            .ellipsize(pango::EllipsizeMode::End)
            .max_width_chars(40)
            .build(),
    );
    let folder = match (&entry.pane, entry.folder.is_empty()) {
        (Some(pane), true) => pane.clone(),
        (Some(pane), false) => format!("{} · {pane}", entry.folder),
        (None, _) => entry.folder.clone(),
    };
    line.append(
        &gtk::Label::builder()
            .label(&folder)
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(pango::EllipsizeMode::Middle)
            .max_width_chars(40)
            .css_classes(["dimmed"])
            .build(),
    );
    gtk::ListBoxRow::builder().child(&line).build()
}

/// The entry the card's first row shows, out of `len` with room for `fit`: moved from `first`
/// just far enough to keep `at` on the card, as a list scrolls to its cursor.
fn window(len: usize, fit: usize, at: usize, first: usize) -> usize {
    let first = match at {
        at if at < first => at,
        at if at >= first + fit => at + 1 - fit,
        _ => first,
    };
    first.min(len.saturating_sub(fit))
}

#[cfg(test)]
mod tests {
    use super::window;

    #[test]
    fn the_card_scrolls_only_as_far_as_the_cursor_needs() {
        // Fewer tabs than rows: every one is on the card, wherever the cursor is.
        assert_eq!(window(4, 10, 3, 0), 0);
        // Fifteen tabs, ten rows: stepping down the first ten moves nothing...
        assert_eq!(window(15, 10, 9, 0), 0);
        // ...the eleventh scrolls by one, and the cursor stays on the last row.
        assert_eq!(window(15, 10, 10, 0), 1);
        // Stepping back up inside the card leaves it where it is.
        assert_eq!(window(15, 10, 5, 1), 1);
        // Round from the end to the front, and back from the front to the end.
        assert_eq!(window(15, 10, 0, 5), 0);
        assert_eq!(window(15, 10, 14, 0), 5);
        // A pane with room for one row shows the cursor alone.
        assert_eq!(window(15, 1, 7, 0), 7);
    }
}

//! Rows marked by Ctrl+click and Shift+click, which context menus, Delete and drags act on,
//! and the range start a Shift+click draws from.

use super::*;
use std::collections::BTreeMap;

/// Marked paths and folder flags from Ctrl+click or Shift+click.
///
/// Folders represent their descendants, so [`fileops::topmost`](crate::fileops::topmost)
/// removes nested entries. This keeps large collapsed-folder selections compact.
pub(super) type Marks = BTreeMap<String, bool>;

/// What is marked and where a Shift range starts, shared by the tree, its factory and its click
/// and motion controllers: a cell each, so a borrow of one never holds up another.
#[derive(Default)]
pub(super) struct Marking {
    /// Sorted marked rows used by context menus and toasts.
    pub(super) marked: RefCell<Marks>,
    /// Shift range anchor, temporarily marked while Shift hovers an otherwise
    /// unmarked list ([`track_shift`]).
    pub(super) start: RefCell<Option<String>>,
    /// Where a Shift+click's range starts: the last row clicked without Shift.
    anchor: RefCell<Option<String>>,
}

impl Tree {
    /// Return sorted topmost marked rows with directory flags; marked
    /// folders represent their descendants.
    pub fn marked(&self) -> Vec<(String, bool)> {
        self.marking
            .marked
            .borrow()
            .iter()
            .map(|(rel, is_dir)| (rel.clone(), *is_dir))
            .collect()
    }

    /// Whether the marked set holds a dependency tree, marked whole through its top folder: read
    /// off the folder's listing, which stays cached while the folder above it is shut.
    pub fn marks_a_dependency(&self) -> bool {
        let cache = self.cache.borrow();
        let dependency = |rel: &str| {
            let store = cache.get(accent_core::path::parent_dir(rel))?;
            (0..store.n_items())
                .filter_map(|i| store.item(i).as_ref().and_then(decode))
                .find(|row| row.rel == rel)
                .map(|row| row.dependency)
        };
        self.marking
            .marked
            .borrow()
            .iter()
            .any(|(rel, is_dir)| *is_dir && dependency(rel) == Some(true))
    }

    /// Whether `rel` is drawn marked: marked itself, or inside a marked folder.
    pub fn is_marked(&self, rel: &str) -> bool {
        is_marked(&self.marking.marked.borrow(), rel)
    }

    /// What a Ctrl+click on the row `rel` does: mark it, or take the mark off it again.
    #[cfg(feature = "bench")]
    pub fn toggle_mark(&self, rel: &str) {
        let Some(row) = find_row(&self.model, rel).and_then(|row| markable(&row)) else {
            return;
        };
        let mut marked = self.marking.marked.borrow_mut();
        toggle(&mut marked, &row, &self.cache);
        redraw_marks(&self.view, &marked, None);
    }

    /// Mark the inclusive range from `from` to `to`, replacing marks or
    /// adding with Ctrl (`add`). `from` is the last non-Shift click.
    #[cfg(feature = "bench")]
    pub fn mark_range(&self, from: &str, to: &str, add: bool) {
        let mut marked = self.marking.marked.borrow_mut();
        mark_range(&mut marked, &self.model, from, to, add);
        redraw_marks(&self.view, &marked, None);
    }

    /// Clear marks and report whether any existed, allowing Escape to
    /// fall through when the tree has no selection to dismiss.
    pub fn clear_marks(&self) -> bool {
        let mut marked = self.marking.marked.borrow_mut();
        if marked.is_empty() {
            return false;
        }
        marked.clear();
        redraw_marks(&self.view, &marked, None);
        true
    }

    /// Take down the start of a range drawn while Shift was held over the list, the key having
    /// been let go or the window left.
    pub fn hide_start(&self) {
        if self.marking.start.borrow_mut().take().is_some() {
            redraw_marks(&self.view, &self.marking.marked.borrow(), None);
        }
    }
}

/// What `row` stands for in marking: a dependency tree is marked only whole, through its top
/// folder, so a row inside one stands for that folder, and any other row for itself.
fn markable(row: &gtk::TreeListRow) -> Option<Row> {
    let mut row = row.clone();
    let mut found = decode(&row.item()?)?;
    // Nothing outside the vault is moved, cut or trashed from the tree.
    if found.outside {
        return None;
    }
    while found.dependency {
        let Some(parent) = row.parent() else { break };
        match parent.item().as_ref().and_then(decode) {
            Some(above) if above.dependency => (row, found) = (parent, above),
            _ => break,
        }
    }
    Some(found)
}

/// Shift anchor: last non-Shift clicked row still listed, otherwise the
/// open-file row, either standing for its dependency tree's top folder ([`markable`]).
fn start_of(
    model: &gtk::TreeListModel,
    anchor: Option<String>,
    open: Option<String>,
) -> Option<Row> {
    [anchor, open]
        .into_iter()
        .flatten()
        .find_map(|rel| markable(&find_row(model, &rel)?))
}

/// Whether `rel` is marked itself or inside a marked folder.
pub(super) fn is_marked(marks: &Marks, rel: &str) -> bool {
    !marks.is_empty()
        && (marks.contains_key(rel) || ancestors(rel).any(|dir| marks.contains_key(dir)))
}

/// Add topmost marks only, omitting descendants represented by marked folders.
fn add_marks(marks: &mut Marks, rows: impl IntoIterator<Item = (String, bool)>) {
    marks.extend(rows);
    let all: Vec<(String, bool)> = std::mem::take(marks).into_iter().collect();
    marks.extend(crate::fileops::topmost(&all));
}

/// Toggle `row`'s mark on Ctrl+click.
///
/// Unmarking inside a marked folder expands its selection into sibling entries down to the
/// excluded row. Use visible tree listings, so currently hidden names also leave the set.
fn toggle(marks: &mut Marks, row: &Row, cache: &RefCell<HashMap<String, gio::ListStore>>) {
    if !is_marked(marks, &row.rel) {
        return add_marks(marks, [(row.rel.clone(), row.is_dir())]);
    }
    if marks.remove(&row.rel).is_some() {
        return;
    }
    let Some(top) = ancestors(&row.rel).find(|dir| marks.contains_key(*dir)) else {
        return;
    };
    marks.remove(top);
    let mut dir = top.to_string();
    loop {
        let mut next = None;
        for (child, is_dir) in listed(cache, &dir) {
            if ancestors(&row.rel).any(|above| above == child) {
                next = Some(child);
            } else if child != row.rel {
                marks.insert(child, is_dir);
            }
        }
        match next {
            Some(child) => dir = child,
            None => break,
        }
    }
}

/// Current listed children of `dir`. [`toggle`] never lists inside a dependency tree, so a
/// dependency row here is a tree's top folder, which marks whole.
fn listed(cache: &RefCell<HashMap<String, gio::ListStore>>, dir: &str) -> Vec<(String, bool)> {
    let Some(store) = cache.borrow().get(dir).cloned() else {
        return Vec::new();
    };
    (0..store.n_items())
        .filter_map(|i| store.item(i).as_ref().and_then(decode))
        .map(|row| (row.rel.clone(), row.is_dir()))
        .collect()
}

/// Mark inclusive tree-order range `from..to`, replacing or adding.
/// Collapsed folders in the range represent their whole contents, and a dependency tree it
/// reaches into is marked whole ([`markable`]).
fn mark_range(marks: &mut Marks, model: &gtk::TreeListModel, from: &str, to: &str, add: bool) {
    let at = |rel| find_row(model, rel).map(|row| row.position());
    let (Some(a), Some(b)) = (at(from), at(to)) else {
        return;
    };
    let rows: Vec<(String, bool)> = (a.min(b)..=a.max(b))
        .filter_map(|i| markable(&model.item(i).and_downcast::<gtk::TreeListRow>()?))
        .map(|row| (row.rel.clone(), row.is_dir()))
        .collect();
    if !add {
        marks.clear();
    }
    add_marks(marks, rows);
}

/// Update visible row marks directly without recreating widgets.
///
/// A factory reset during a click removes its target before activation. The factory still
/// reads marks on bind so recycled rows regain their state.
pub(super) fn redraw_marks(view: &gtk::ListView, marked: &Marks, start: Option<&str>) {
    for expander in expanders(view) {
        let rel = expander
            .list_row()
            .and_then(|row| row.item())
            .as_ref()
            .and_then(decode)
            .map(|row| row.rel);
        set_class(
            &expander,
            MARKED,
            rel.is_some_and(|rel| is_marked(marked, &rel) || start == Some(rel.as_str())),
        );
    }
}

/// Open a row on a plain click and handle marked-row selection, ahead of the list's own click.
///
/// A click opens a file or toggles a folder on its release, once it is not a drag, and selects
/// the row; the list's own click is claimed from it, the tree doing all a click does. Ctrl
/// toggles marks; Shift replaces with the anchor range, or adds with Ctrl. Context
/// menus, Delete and drags act on the set. Capture claiming prevents opening or toggling
/// rows; plain clicks and blank-area clicks clear marks. A row inside a dependency tree marks
/// the tree's top folder ([`markable`]), as batch operations must not edit inside it.
pub(super) fn marking(
    model: &gtk::TreeListModel,
    cache: &Rc<RefCell<HashMap<String, gio::ListStore>>>,
    marking: &Rc<Marking>,
    active: &Rc<RefCell<Option<String>>>,
    on_activate: &Rc<impl Fn(char, &str, bool) + 'static>,
) -> gtk::GestureClick {
    let click = gtk::GestureClick::builder()
        .button(gdk::BUTTON_PRIMARY)
        .propagation_phase(gtk::PropagationPhase::Capture)
        .build();
    // The row a plain press landed on, which its release opens.
    let pressed: Rc<RefCell<Option<String>>> = Rc::default();
    click.connect_pressed({
        let (marking, active, cache, model, on_activate, pressed) = (
            marking.clone(),
            active.clone(),
            cache.clone(),
            model.clone(),
            on_activate.clone(),
            pressed.clone(),
        );
        move |gesture, presses, x, y| {
            let Marking {
                marked,
                start,
                anchor,
            } = &*marking;
            let Some(view) = gesture.widget().and_downcast::<gtk::ListView>() else {
                return;
            };
            // A row's own button (a folder outside the vault's ×) takes its click itself.
            if on_button(&view, x, y) {
                pressed.take();
                return;
            }
            let held = gesture.current_event_state();
            let ctrl = held.contains(crate::platform::PRIMARY_MODIFIER);
            let shift = held.contains(gdk::ModifierType::SHIFT_MASK);
            let plain = (!ctrl && !shift).then(|| row_at(&view, x, y)).flatten();
            *pressed.borrow_mut() = plain
                .as_ref()
                .filter(|_| presses == 1)
                .map(|r| r.rel.clone());
            // The second press of a double click, which the list would activate again: the first
            // one opened a file as a preview, and this keeps it; a folder it toggled stays so.
            if presses == 2
                && let Some(row) = plain
            {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                if !row.is_dir() && row.kind != HEADER {
                    on_activate(row.kind, &row.rel, true);
                }
                return;
            }
            let row = list_row_at(&view, x, y).and_then(|row| markable(&row));
            let mut marks = marked.borrow_mut();
            match row {
                Some(row) if shift => {
                    // From where a range starts, else the row alone; Shift leaves the anchor
                    // where it is.
                    let from = start_of(&model, anchor.borrow().clone(), active.borrow().clone())
                        .map_or_else(|| row.rel.clone(), |from| from.rel);
                    mark_range(&mut marks, &model, &from, &row.rel, ctrl);
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                }
                Some(row) if ctrl => {
                    toggle(&mut marks, &row, &cache);
                    *anchor.borrow_mut() = Some(row.rel);
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                }
                // A press on a marked row may start a drag that carries the set, so the marks
                // stay until it turns out to be a click, which opens the row on its release.
                Some(row) if is_marked(&marks, &row.rel) => {
                    *anchor.borrow_mut() = Some(row.rel);
                    return;
                }
                row => {
                    *anchor.borrow_mut() = row.map(|row| row.rel);
                    if marks.is_empty() {
                        return;
                    }
                    marks.clear();
                }
            }
            start.replace(None);
            redraw_marks(&view, &marks, None);
        }
    });
    click.connect_released({
        let (marking, model, on_activate) = (marking.clone(), model.clone(), on_activate.clone());
        move |gesture, presses, x, y| {
            let Some(rel) = pressed.take().filter(|_| presses == 1) else {
                return;
            };
            let Some(view) = gesture.widget().and_downcast::<gtk::ListView>() else {
                return;
            };
            if row_at(&view, x, y).is_some_and(|row| row.rel == rel)
                && let Some(row) = find_row(&model, &rel)
            {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                open_row(&view, &marking.marked, &*on_activate, &row);
                // The row clicked is what the keys act on next, a folder's too as in VS Code
                // (user decision 2026-10-29), until the tab in front changes; a file already in
                // front opens no tab that would select it.
                select(&view, Some(&rel));
            }
        }
    });
    click
}

/// Show the Shift range anchor while Shift is held over the list.
pub(super) fn track_shift(
    view: &gtk::ListView,
    model: &gtk::TreeListModel,
    marking: &Rc<Marking>,
    active: &Rc<RefCell<Option<String>>>,
) {
    // Holding Shift over the list draws the row a Shift+click would range from marked, while
    // nothing is: it need not be the selected row, the last click being where a range starts.
    // Shown as the pointer moves rather than on the key itself, so a capital typed with the
    // pointer resting on the list lights nothing; `Tree::hide_start` takes it down when the key
    // is let go.
    let show_start = {
        let (marking, active, model) = (marking.clone(), active.clone(), model.clone());
        move |motion: &gtk::EventControllerMotion, held: bool| {
            let Marking {
                marked,
                start,
                anchor,
            } = &*marking;
            let Some(view) = motion.widget().and_downcast::<gtk::ListView>() else {
                return;
            };
            let marks = marked.borrow();
            let want = held && marks.is_empty();
            if want == start.borrow().is_some() {
                return;
            }
            let row = want
                .then(|| start_of(&model, anchor.borrow().clone(), active.borrow().clone()))
                .flatten();
            *start.borrow_mut() = row.map(|row| row.rel);
            redraw_marks(&view, &marks, start.borrow().as_deref());
        }
    };
    let held = |motion: &gtk::EventControllerMotion| {
        motion
            .current_event_state()
            .contains(gdk::ModifierType::SHIFT_MASK)
    };
    let motion = gtk::EventControllerMotion::new();
    motion.connect_enter({
        let show_start = show_start.clone();
        move |motion, _, _| show_start(motion, held(motion))
    });
    motion.connect_motion({
        let show_start = show_start.clone();
        move |motion, _, _| show_start(motion, held(motion))
    });
    motion.connect_leave(move |motion| show_start(motion, false));
    view.add_controller(motion);
}

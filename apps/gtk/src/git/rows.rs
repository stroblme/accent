//! The rows the changes list and the history share, a changed file's line, the actions a row
//! reveals, the layouts a recycled row is built into, and the batched fills that leave the rows a
//! change does not touch alone.

use super::*;

/// Shared changed-file row: icon, status, name and directory. Callers append actions; binders
/// use sibling order. Align the icon with tree-folder icons through `changes::FILE_INSET`, and
/// create [`dir_label`] lazily.
pub(super) fn file_line() -> gtk::Box {
    let icon = gtk::Image::new();
    let letter = gtk::Label::builder().width_chars(1).build();
    for class in ["dimmed", "numeric", "monospace"] {
        letter.add_css_class(class);
    }
    let name = gtk::Label::builder()
        .xalign(0.0)
        .ellipsize(pango::EllipsizeMode::End)
        .build();

    let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    for child in [
        icon.upcast_ref::<gtk::Widget>(),
        letter.upcast_ref(),
        name.upcast_ref(),
    ] {
        row.append(child);
    }
    row
}

/// A [`file_line`]'s directory, dimmed. Ellipsized at the start: what tells two `notes/…/index.md`
/// apart is the end of the path. Grouped by folder, the changes list shows none, so its rows are
/// a label lighter for it ([`part`]).
fn dir_label() -> gtk::Label {
    let dir = gtk::Label::builder()
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(pango::EllipsizeMode::Start)
        .build();
    dir.add_css_class("dimmed");
    dir
}

/// Bind a changed file's icon, status, name and directory to a [`file_line`] in either list.
///
/// `dir` is the visible label, empty beneath a folder row. Without it, the name takes the
/// directory label's width and spacing so truncation stays consistent.
pub(super) fn bind_file_line(row: &gtk::Box, icon: &str, letter: char, path: &str, dir: &str) {
    let Some(image) = row.first_child().and_downcast::<gtk::Image>() else {
        return;
    };
    let Some(mark) = image.next_sibling().and_downcast::<gtk::Label>() else {
        return;
    };
    image.set_icon_name(Some(icon));
    let Some(name) = mark.next_sibling().and_downcast::<gtk::Label>() else {
        return;
    };
    mark.set_text(&letter.to_string());
    name.set_text(split_name(path).1);
    name.set_hexpand(dir.is_empty());
    name.set_margin_end(match dir.is_empty() {
        true => row.spacing(),
        false => 0,
    });
    let directory = name.next_sibling().and_downcast::<gtk::Label>();
    if let Some(directory) = part(directory, !dir.is_empty(), || {
        let directory = dir_label();
        directory.insert_after(row, Some(&name));
        directory
    }) {
        directory.set_text(dir);
    }
}

/// Build row action buttons on first reveal and retain them. Avoid constructing unused buttons
/// for every list item; focus reveals them before Tab navigation through [`reveal_on_hover`].
pub(super) fn revealed_actions(
    item: &gtk::ListItem,
    build: impl Fn(&gtk::ListItem) -> gtk::Box + 'static,
) -> gtk::Revealer {
    let revealer = crate::widgets::hover_revealer();
    revealer.connect_reveal_child_notify(glib::clone!(
        #[weak]
        item,
        move |revealer| {
            if revealer.child().is_none() && revealer.reveals_child() {
                revealer.set_child(Some(&build(&item)));
            }
        }
    ));
    revealer
}

/// Read a list row where the answer is smaller than the row.
///
/// [`boxed`] is the one to reach for, but a scan over the whole store — which commit is at which
/// row — would clone a `LogItem`'s several `String`s per row to answer a `bool`.
pub(super) fn peek<T: 'static, R>(
    object: Option<glib::Object>,
    read: impl FnOnce(&T) -> R,
) -> Option<R> {
    Some(read(
        &object?.downcast::<glib::BoxedAnyObject>().ok()?.borrow(),
    ))
}

/// Fill a store in [`FILL_CHUNK`] batches, first immediately and then on idle. Bounded widget
/// construction gives the main loop frames between large list updates.
#[derive(Default)]
pub(super) struct Fill(Rc<RefCell<Option<glib::SourceId>>>);

/// A run of a store's rows to replace: where it starts and how many rows it replaces, both as the
/// store holds them before any run is spliced, and what replaces them.
type Run = (u32, u32, Vec<glib::BoxedAnyObject>);

impl Fill {
    /// Splice sorted, disjoint `runs` from bottom to top so original positions remain valid.
    /// Each chunk takes the place of as many of the rows it replaces, one chunk per turn, so a
    /// list whose every row changes — a commit renaming the lanes below it — never empties to
    /// fill again. Pause while `hold` is true; `done` runs when all items land.
    ///
    /// Separate runs retain untouched focus and scroll anchors, unlike replacing one span across
    /// distant changes.
    pub(super) fn splice(
        &self,
        store: &gio::ListStore,
        runs: Vec<Run>,
        hold: impl Fn() -> bool + 'static,
        done: impl FnOnce() + 'static,
    ) {
        self.cancel();
        let n = i64::from(store.n_items());
        // How many rows the runs below the one being spliced add.
        let mut grown = 0;
        // Per run still to splice: the rows after it once the runs below are in, how many of the
        // rows it replaces are still there, and the rows still to come.
        let mut pending = Vec::new();
        for (at, removed, mut items) in runs.into_iter().rev() {
            let tail = n - i64::from(at + removed) + grown;
            grown += items.len() as i64 - i64::from(removed);
            let rest = items.split_off(items.len().min(FILL_CHUNK));
            let now = match rest.is_empty() {
                true => removed,
                false => removed.min(items.len() as u32),
            };
            store.splice(at, now, &items);
            if !rest.is_empty() {
                pending.push((tail as u32, removed - now, rest.into_iter()));
            }
        }
        if pending.is_empty() {
            return done();
        }
        let (store, slot, mut done) = (store.downgrade(), self.0.clone(), Some(done));
        let id = glib::idle_add_local(move || {
            let Some(store) = store.upgrade().filter(|_| !hold()) else {
                slot.take();
                return glib::ControlFlow::Break;
            };
            let (tail, old, rest) = &mut pending[0];
            let chunk: Vec<_> = rest.by_ref().take(FILL_CHUNK).collect();
            let replaced = match rest.len() {
                0 => *old,
                _ => (*old).min(chunk.len() as u32),
            };
            store.splice(store.n_items() - *tail - *old, replaced, &chunk);
            *old -= replaced;
            if rest.len() == 0 {
                pending.remove(0);
            }
            if !pending.is_empty() {
                return glib::ControlFlow::Continue;
            }
            slot.take();
            if let Some(done) = done.take() {
                done();
            }
            glib::ControlFlow::Break
        });
        self.0.replace(Some(id));
    }

    /// Stop a fill under way, saying whether there was one: what it had not spliced yet is not.
    pub(super) fn cancel(&self) -> bool {
        self.0.take().map(glib::SourceId::remove).is_some()
    }
}

/// The runs of `rows` that differ from what `store` holds, as [`Fill::splice`] takes them. The rows
/// the two share are left out (Myers' diff, `git diff`'s), so their widgets stay where they are.
pub(super) fn changed_runs<T: Clone + Eq + std::hash::Hash + 'static>(
    store: &gio::ListStore,
    rows: &[T],
) -> Vec<Run> {
    let held: Vec<T> = (0..store.n_items())
        .filter_map(|i| boxed(store.item(i)))
        .collect();
    similar::capture_diff_slices(similar::Algorithm::Myers, &held, rows)
        .iter()
        .map(similar::DiffOp::as_tag_tuple)
        .filter(|(tag, ..)| *tag != similar::DiffTag::Equal)
        .map(|(_, old, new)| {
            let items = rows[new].iter().cloned().map(glib::BoxedAnyObject::new);
            (old.start as u32, old.len() as u32, items.collect())
        })
        .collect()
}

/// A row of the changes list or the history: a stack of the layouts the items bound to it have
/// needed, so a recycled row can be any of them ([`layout`]). Not homogeneous: a header's button is
/// taller than an entry, a commit two lines to a file's one, and every row taking the tallest
/// height would turn the list into a ladder.
///
/// The stack carries the row's tooltip. Where the pointer comes straight from another row's,
/// GTK hides that one on the motion that brings it here and arms this one only on the next,
/// which a flick that stops at once never sends (ISSUES.md); asking again on the way in arms it.
pub(super) fn row_stack() -> gtk::Stack {
    let stack = gtk::Stack::builder()
        .hhomogeneous(false)
        .vhomogeneous(false)
        .build();
    let enter = gtk::EventControllerMotion::new();
    enter.connect_enter(|enter, _, _| {
        if let Some(stack) = enter.widget() {
            stack.trigger_tooltip_query();
        }
    });
    stack.add_controller(enter);
    stack
}

/// Build a row layout on its first binding, then return it for filling. Avoid constructing every
/// possible layout when most rows use just one kind.
pub(super) fn layout<W: IsA<gtk::Widget>>(
    stack: &gtk::Stack,
    name: &str,
    build: impl FnOnce() -> W,
) -> W {
    let child = match stack.child_by_name(name).and_downcast::<W>() {
        Some(child) => child,
        None => {
            let child = build();
            stack.add_named(&child, Some(name));
            child
        }
    };
    stack.set_visible_child(&child);
    child
}

/// Create an optional row part with `make` only when first shown, then hide and reuse it.
/// `found` retrieves an existing part. Lazy construction avoids paying for unused widgets across
/// large recycled lists.
pub(super) fn part<W: IsA<gtk::Widget>>(
    found: Option<W>,
    shown: bool,
    make: impl FnOnce() -> W,
) -> Option<W> {
    if let Some(found) = &found {
        found.set_visible(shown);
    }
    shown.then(|| found.unwrap_or_else(make))
}

/// What a list row carries. Every store in this pane holds [`glib::BoxedAnyObject`]s, and every
/// reader of one wants a clone: the data under a recycled row is replaced without the widgets
/// being rebuilt, so nothing here may hold a borrow past the call that took it.
pub(super) fn boxed<T: Clone + 'static>(object: Option<glib::Object>) -> Option<T> {
    Some(
        object?
            .downcast::<glib::BoxedAnyObject>()
            .ok()?
            .borrow::<T>()
            .clone(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_runs_leave_the_rows_a_change_does_not_touch_alone() {
        let runs = |held: &[&'static str], rows: &[&'static str]| {
            let store = gio::ListStore::new::<glib::BoxedAnyObject>();
            for row in held {
                store.append(&glib::BoxedAnyObject::new(*row));
            }
            changed_runs(&store, rows)
                .into_iter()
                .map(|(at, removed, items)| {
                    let items: Vec<&str> = items.iter().map(|i| *i.borrow::<&str>()).collect();
                    (at, removed, items)
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(runs(&["a", "b"], &["a", "b"]), [], "nothing");
        // Staging `b` opens a Staged section above and takes `b` out of Changes: the rows between
        // the two keep their widgets, as do the rows after.
        assert_eq!(
            runs(&["C", "a", "b", "c"], &["S", "B", "C", "a", "c"]),
            [(0, 0, vec!["S", "B"]), (2, 1, vec![])]
        );
        assert_eq!(runs(&["a", "c"], &["a", "b", "c"]), [(1, 0, vec!["b"])]);
    }
}

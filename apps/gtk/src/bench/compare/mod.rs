//! Comparison drills for disk copies, two blobs and Git revisions.
//! `disk` covers note comparisons, `git` covers Git-pane rows, and this module holds shared
//! helpers.

use super::diagnostics::diagnostic;
use super::*;
use accent_api::{Fold, Severity};

mod disk;
mod drawing;
mod git;
mod large;
mod merge;

pub(super) use disk::{
    bench_compare, bench_compare_conflict, bench_compare_diag, bench_compare_folds,
    bench_compare_gap, bench_compare_gutter, bench_compare_left, bench_compare_page,
    bench_compare_press, bench_compare_reader, bench_compare_runaway, bench_compare_unfold,
};
pub(super) use drawing::bench_compare_drawing;
pub(super) use git::{
    bench_compare_clicks, bench_compare_lines, bench_compare_pads, bench_compare_pick,
    bench_compare_row, bench_compare_session, bench_compare_stale, bench_compare_typing,
};
pub(super) use large::bench_compare_large;
pub(super) use merge::bench_compare_merge;

/// `released`: a view with line numbers let go of ([`crate::editor::release`]) while a window
/// still has it as its focus, as a window keeps a view that left it until its next frame. This
/// window is never shown, so it has no next frame and the release always comes first, which a
/// restored comparison met only when its idle beat the frame (`compare_loading` on a slow
/// runner). Then the window lets go of its focus, which tells the view it lost the keyboard: a
/// view disposed with its gutters by then is a GTK critical, fatal in a drill.
pub(super) fn bench_compare_released(app: &Rc<App>) {
    let window = gtk::Window::new();
    let view = sourceview5::View::new();
    view.set_show_line_numbers(true);
    window.set_child(Some(&gtk::ScrolledWindow::builder().child(&view).build()));
    let focused = view.grab_focus();
    window.set_child(None::<&gtk::Widget>);
    crate::editor::release(&view);
    let app = app.clone();
    glib::timeout_add_local_once(Duration::from_millis(300), move || {
        let released = view.parent().is_none();
        GtkWindowExt::set_focus(&window, None::<&gtk::Widget>);
        println!("bench compare_released focused={focused} released={released}");
        window.destroy();
        bench_quit(&app);
    });
}

/// What the newest toast over the window reads, whatever it says: [`bench_said`] looks for a
/// failure.
pub(super) fn bench_toast(app: &Rc<App>) -> Option<String> {
    app.toasts.shown().into_iter().next()
}

/// Type a character on `line`, or the first change, at fraction `at`. Report shared-range
/// changes, scroll movement, immediate/settled misalignment and overlay visibility changes;
/// expected: 0, false, 0, 0, 0. `padded` and `padded_after` verify alignment padding survives
/// insertion; `scroll` confirms room for drift.
fn bench_compare_type(tab: &Rc<Tab>, at: f64, line: Option<i32>, then: impl FnOnce() + 'static) {
    let tab = tab.clone();
    glib::timeout_add_local_once(Duration::from_millis(300), move || {
        let (Some(compare), Some(adj)) = (tab.comparison(), tab.view.vadjustment()) else {
            return then();
        };
        let found = match line {
            Some(n) => tab.buffer.iter_at_line(n),
            None => compare.opens_at().map(|o| tab.buffer.iter_at_offset(o)),
        };
        let Some(line) = found else {
            println!("bench compare_type at={at} no_change");
            return then();
        };
        let padded = is_padded(&tab, &line);
        let mut end = line;
        end.forward_to_line_end();
        let offset = line.offset() + ((end.offset() - line.offset()) as f64 * at) as i32;
        // Kept as a number: the insert below invalidates every iter into the buffer.
        let number = line.line();
        let mark = tab.buffer.create_mark(None, &line, true);
        tab.view.scroll_to_mark(&mark, 0.0, true, 0.0, 0.5);
        tab.buffer.delete_mark(&mark);
        glib::timeout_add_local_once(Duration::from_millis(300), move || {
            let (value, moves, flips) = (adj.value(), Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
            let count = |n: &Rc<Cell<u32>>| {
                let n = n.clone();
                move || n.set(n.get() + 1)
            };
            // A change of the range, not a notify: GTK re-sets an unchanged one at the bottom.
            let (tick, upper) = (count(&moves), Cell::new(adj.upper()));
            let mut ids = vec![(
                adj.clone().upcast::<glib::Object>(),
                adj.connect_upper_notify(move |a| {
                    if upper.replace(a.upper()) != a.upper() {
                        tick();
                    }
                }),
            )];
            // The overlaid buttons sit one level down, on the view's text child.
            let mut stack = vec![tab.view.clone().upcast::<gtk::Widget>()];
            while let Some(widget) = stack.pop() {
                let mut child = widget.first_child();
                while let Some(c) = child {
                    let tick = count(&flips);
                    ids.push((
                        c.clone().upcast(),
                        c.connect_visible_notify(move |_| tick()),
                    ));
                    child = c.next_sibling();
                    stack.push(c);
                }
            }
            // Through the caret, as a keystroke goes in: `diff::reclaim` reads it to know which
            // line was typed into.
            tab.buffer.place_cursor(&tab.buffer.iter_at_offset(offset));
            tab.buffer.insert_at_cursor("x");
            // Read back where the character went in, which is where GTK reads the line's spacing
            // from: a tag that began at the line's first character is behind it now.
            let padded_after = is_padded(&tab, &tab.buffer.iter_at_offset(offset));
            let now = compare.misaligned();
            glib::timeout_add_local_once(Duration::from_millis(500), move || {
                println!(
                    "bench compare_type at={at} line={number} padded={padded} padded_after={padded_after} upper_moves={} value_moved={} misaligned_now={now} misaligned={} flips={} scroll={value}/{}",
                    moves.get(),
                    adj.value() != value,
                    compare.misaligned(),
                    flips.get(),
                    adj.upper() - adj.page_size(),
                );
                for (object, id) in ids {
                    object.disconnect(id);
                }
                then();
            });
        });
    });
}

/// Whether the paragraph at `at` carries alignment padding above or below it, which is what GTK
/// lays the line out with and what a character typed at the line's start must not take away.
fn is_padded(tab: &Rc<Tab>, at: &gtk::TextIter) -> bool {
    let (above, below) = (tab.view.pixels_above_lines(), tab.view.pixels_below_lines());
    at.tags().iter().any(|t| {
        (t.is_pixels_above_lines_set() && t.pixels_above_lines() > above)
            || (t.is_pixels_below_lines_set() && t.pixels_below_lines() > below)
    })
}

/// Wait until `compare` has laid its rows and let go of where it was keeping the view — the first
/// hunk as it opens, the scroll a run was opened at, the top line across a rewrap — or ten
/// seconds, and then for the frame that allocates its buttons where the last relayout put them. A
/// drill's scroll made before that is taken back once the rows are laid.
pub(super) async fn settled(compare: &diff::Compare) {
    until("compare", "settled", 10_000, || compare.settled()).await;
    let Some(clock) = compare.widget().frame_clock() else {
        return;
    };
    let (done, painted) = futures_channel::oneshot::channel();
    let done = Cell::new(Some(done));
    let id = clock.connect_after_paint(move |_| {
        if let Some(done) = done.take() {
            let _ = done.send(());
        }
    });
    clock.request_phase(gdk::FrameClockPhase::AFTER_PAINT);
    let _ = painted.await;
    clock.disconnect(id);
}

/// The view of one pane of a comparison, `widget`: the left one, or the right with `end`.
pub(super) fn pane_view(widget: &gtk::Widget, end: bool) -> Option<gtk::TextView> {
    // The columns are under the strips' overlay.
    let paned = widget.downcast_ref::<gtk::Overlay>()?.child()?;
    let paned = paned.downcast_ref::<gtk::Paned>()?;
    let pane = match end {
        true => paned.end_child(),
        false => paned.start_child(),
    }?;
    find_widget(&pane, &|w| w.is::<gtk::TextView>())?
        .downcast()
        .ok()
}

fn bench_compare_line(compare: &diff::Compare) -> String {
    let (rows, hunks, hidden, buttons) = compare.counts();
    format!(
        "rows={rows} hunks={hunks} hidden={hidden} buttons={buttons} misaligned={} skew={}",
        compare.misaligned(),
        compare.skew()
    )
}

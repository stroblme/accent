//! The palette's rows as a typed query puts its answer in place of the ones listed.

use super::*;

/// `ACCENT_BENCH_SWITCHER=typed:<action>[,<recents>];<query>;…` opens the palette by
/// `win.<action>` (`palette-files`, `palette-commands`, `open-recent`), `<recents>` remote
/// addresses put in the recent list first, and once it has opened puts each query in its entry
/// whole (a lead `^`, `~` or `>` moves the list first, below): `bench switcher typed query
/// rows=<listed> frames_cpu_ms=<each frame that took a millisecond or more of the main thread>
/// worst_cpu_ms hold_ms=<the longest the main thread was held, `search::holds`> cpu_ms=<the main
/// thread's over the wait> widgets=<the list's row widgets> selected scroll of=<upper, page>`.
pub(super) fn bench_typed(app: &Rc<App>, arg: &str) {
    let mut parts = arg.split(';');
    let head = parts.next().unwrap_or("");
    let (action, recents) = head
        .split_once(',')
        .map_or((head, 0), |(action, n)| (action, n.parse().unwrap_or(0)));
    let action = action.to_string();
    let queries: Vec<String> = parts.map(str::to_string).collect();
    {
        let mut config = app.config.borrow_mut();
        for host in 0..recents {
            config.touch_recent(Path::new(&format!("ssh://host{host}/srv/notes")));
        }
    }
    let app = app.clone();
    glib::spawn_future_local(async move {
        until("typed", "reconciled", 120_000, || app.reconciled.get()).await;
        // For the palette's list, which the reconcile asked for, to land.
        glib::timeout_future(Duration::from_millis(1000)).await;
        let _ = WidgetExt::activate_action(&app.window, &format!("win.{action}"), None);
        // Past the opening and the rows handed over after it.
        glib::timeout_future(Duration::from_millis(1500)).await;
        let dialog = app.window.visible_dialog();
        let entry = dialog
            .as_ref()
            .and_then(|d| find_search_entry(d.upcast_ref()));
        let list = dialog.as_ref().and_then(|d| {
            find_widget(d.upcast_ref(), &|w| w.is::<gtk::ListView>())
                .and_downcast::<gtk::ListView>()
        });
        let (Some(entry), Some(rows), Some(list)) =
            (entry, dialog.as_ref().and_then(palette_rows), list)
        else {
            println!("bench switcher typed dialog=none");
            return bench_quit(&app);
        };
        for query in queries {
            // A query led by `^` is typed into the list scrolled to its end, one led by `~` into
            // it scrolled half way, and one led by `>` with the highlight moved to row 30 as the
            // keys move it.
            let adj = list.vadjustment();
            let query = match query.chars().next() {
                Some(lead @ ('^' | '~' | '>')) => {
                    match (lead, &adj) {
                        ('^', Some(adj)) => adj.set_value(adj.upper()),
                        ('~', Some(adj)) => adj.set_value((adj.upper() - adj.page_size()) / 2.0),
                        _ => {
                            let to = 30.min(list.model().map_or(0, |m| m.n_items()).max(1) - 1);
                            if let Some(s) = list.model().and_downcast::<gtk::SingleSelection>() {
                                s.set_selected(to);
                            }
                            list.scroll_to(to, gtk::ListScrollFlags::NONE, None);
                        }
                    }
                    glib::timeout_future(Duration::from_millis(300)).await;
                    query[1..].to_string()
                }
                _ => query,
            };
            let frames = search::frames(&app.window);
            let hold = search::holds();
            let asked = cpu();
            // The new text in before the old goes, as a typed key leaves it: an entry emptied on
            // the way, as `set_text` empties it, asks the empty query at once.
            let old = entry.text().chars().count() as i32;
            entry.insert_text(&query, &mut old.clone());
            entry.delete_text(0, old);
            glib::timeout_future(Duration::from_millis(1000)).await;
            let costs = search::frame_costs(&frames.borrow());
            let worst = costs.iter().map(|(_, cpu)| *cpu).fold(0.0, f64::max);
            let shown: Vec<String> = costs.iter().map(|(_, cpu)| format!("{cpu:.0}")).collect();
            println!(
                "bench switcher typed query={query:?} rows={} frames_cpu_ms={shown:?} \
                 worst_cpu_ms={worst:.1} hold_ms={:.1} cpu_ms={:.0} widgets={} selected={:?} \
                 scroll={:?} of={:?}",
                rows.n_items(),
                hold.get(),
                (cpu() - asked) as f64 / 1e6,
                list.observe_children().n_items(),
                list.model()
                    .and_downcast::<gtk::SingleSelection>()
                    .map(|s| s.selected()),
                adj.as_ref().map(|a| a.value()),
                adj.as_ref().map(|a| (a.upper(), a.page_size())),
            );
        }
        bench_quit(&app);
    });
}

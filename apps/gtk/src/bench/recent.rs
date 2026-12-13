//! Open a recent vault in place of the window's own, through XTEST.

use super::*;

/// `ACCENT_BENCH_SWITCHER=recent:<other vault>,<rel>` puts `<other vault>` (an absolute path) in
/// the recent list, types into `<rel>` without saving it, opens Open Recent and sends Shift+Return
/// on its first row. `bench recent shift_return` says whether the other vault's window opened,
/// this one closed and the note was written by the close. From the other window a Shift+click on
/// this vault's row then opens it again and closes that one (`shift_click`).
pub(super) fn bench_recent(app: &Rc<App>, arg: &str) {
    // Every window installs the drills, and this one opens two more.
    static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if STARTED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let Some((other, rel)) = arg.split_once(',') else {
        eprintln!("ACCENT_BENCH_SWITCHER=recent:<other vault>,<rel>");
        return bench_quit(app);
    };
    let (other, rel) = (PathBuf::from(other), rel.to_string());
    app.config.borrow_mut().touch_recent(&other);
    app.open_path(&rel);
    let app = app.clone();
    glib::spawn_future_local(async move {
        glib::timeout_future(Duration::from_millis(1500)).await;
        let (Some(shell), Some(own)) = (
            app.shell.upgrade(),
            app.key.borrow().saved_as().map(Path::to_path_buf),
        ) else {
            return bench_quit(&app);
        };
        let file = app.root().join(&rel);
        let written =
            || std::fs::read_to_string(&file).is_ok_and(|text| text.contains("unsaved line"));
        let _ = WidgetExt::activate_action(&app.window, "win.open-recent", None);
        glib::timeout_future(Duration::from_millis(800)).await;
        super::git::xtest("move 700 450; focus").await;
        // Typed just before the key, so the close has it to write and the second's autosave has
        // not come round yet: `set_text` would load a text and leave the tab unmodified.
        let tab = app.open_tabs().into_iter().find(|t| t.rel() == rel);
        if let Some(tab) = &tab {
            tab.buffer
                .insert(&mut tab.buffer.end_iter(), "\nunsaved line\n");
        }
        let (modified, before) = (
            tab.as_ref().is_some_and(|t| t.save.modified.get()),
            written(),
        );
        super::git::xtest("key shift+Return").await;
        glib::timeout_future(Duration::from_millis(1500)).await;
        let there = shell.app_for(&other);
        println!(
            "bench recent shift_return opened={} closed={} modified={modified} \
             written_before={before} written={}",
            there.is_some(),
            !app.window.is_visible(),
            written(),
        );
        // This window lets go, as the shell has, before its vault opens again.
        drop((tab, app));
        let Some(there) = there else {
            return;
        };

        let _ = WidgetExt::activate_action(&there.window, "win.open-recent", None);
        glib::timeout_future(Duration::from_millis(800)).await;
        let row = there.window.visible_dialog().and_then(|dialog| {
            find_widget(dialog.upcast_ref(), &|w| w.is::<gtk::ListView>())?.first_child()
        });
        let (sx, sy) = there.window.surface_transform();
        let at = row.and_then(|row| {
            let middle = graphene::Point::new(row.width() as f32 / 2.0, row.height() as f32 / 2.0);
            row.compute_point(&there.window, &middle)
        });
        if let Some(at) = at {
            let (x, y) = (at.x() as f64 + sx, at.y() as f64 + sy);
            super::git::xtest(&format!(
                "move {x:.0} {y:.0}; keydown shift; down; up; keyup shift"
            ))
            .await;
        }
        glib::timeout_future(Duration::from_millis(1500)).await;
        let back = shell.app_for(&own);
        println!(
            "bench recent shift_click opened={} closed={}",
            back.is_some(),
            !there.window.is_visible(),
        );
        bench_quit(back.as_ref().unwrap_or(&there));
    });
}

/// One frame painted while Open Recent opens: when it began, when its layout (the animations'
/// ticks with it) and its paint ended, the main thread's CPU time in it, how far the dialog's
/// opening had come in it, its content's scale and opacity as the window draws them, and the
/// rows its list held.
struct Frame {
    began: Instant,
    phases: [Instant; 2],
    cpu_ms: f64,
    open: Option<(f64, f64)>,
    rows: u32,
}

impl Frame {
    fn moving(&self) -> bool {
        self.open
            .is_none_or(|(scale, opacity)| (scale - 1.0).abs() > 1e-3 || opacity < 1.0)
    }

    /// The layout and paint phases' own times, in ms.
    fn ms(&self) -> [f64; 2] {
        let [l, p] = self.phases;
        [(l, self.began), (p, l)].map(|(b, a)| (b - a).as_secs_f64() * 1e3)
    }
}

/// `ACCENT_BENCH_SWITCHER=opening:<rounds>,<recents>[,<rel>…]` puts `<recents>` vaults in the
/// recent list, the vault's top folders and as many remote addresses as it takes, which Open
/// Recent lists with its two openers, opens each `<rel>` as a tab, then `<rounds>` times as the
/// window comes up, and `<rounds>` more once the vault is reconciled, presses `Ctrl+R` through
/// XTEST and times Open Recent from the key to the first frame that draws it and on through its
/// opening: `bench opening <round> indexing=<the vault not yet reconciled>
/// action_ms=<the key to the action's end> action_cpu_ms=<the main thread's CPU time in it>
/// first_ms=<the key to that frame> first_scale=<how far open it is drawn there> settled_ms=<the
/// key to the frame it stops moving in> frames=<painted between the two> worst_gap_ms
/// cpu_ms=<the main thread's, over the round> rows=<the list's row widgets in that first frame>/<in
/// the round's last>`, then each frame from the key to the settling:
/// `bench opening_frame <round> <ms after the key> layout=<ms> paint=<ms> cpu=<ms> rows scale
/// opacity`.
pub(super) fn bench_opening(app: &Rc<App>, arg: &str) {
    let mut args = arg.split(',');
    let mut number = || -> usize { args.next().and_then(|n| n.parse().ok()).unwrap_or(5) };
    let (rounds, recents) = (number(), number());
    let rels: Vec<String> = args.map(str::to_string).collect();
    {
        let mut config = app.config.borrow_mut();
        let folders: Vec<PathBuf> = std::fs::read_dir(app.root())
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .take(recents)
            .collect();
        for dir in &folders {
            config.touch_recent(dir);
        }
        for host in 0..recents - folders.len() {
            config.touch_recent(Path::new(&format!("ssh://host{host}/srv/notes")));
        }
    }
    for rel in &rels {
        app.open_path(rel);
    }
    let (Some(clock), Some(action)) = (
        app.window.frame_clock(),
        app.window
            .lookup_action("open-recent")
            .and_downcast::<gio::SimpleAction>(),
    ) else {
        return bench_quit(app);
    };
    let key: Rc<Cell<Option<(Instant, u64)>>> = Rc::default();
    let acted: Rc<Cell<Option<(Instant, u64)>>> = Rc::default();
    let frames: Rc<RefCell<Vec<Frame>>> = Rc::default();
    let pressed = gtk::EventControllerKey::new();
    pressed.set_propagation_phase(gtk::PropagationPhase::Capture);
    pressed.connect_key_pressed({
        let key = key.clone();
        move |_, k, _, state| {
            if k == gdk::Key::r && state.contains(gdk::ModifierType::CONTROL_MASK) {
                key.set(Some((Instant::now(), super::cpu())));
            }
            glib::Propagation::Proceed
        }
    });
    app.window.add_controller(pressed);
    // Connected after the window's own handler, so this runs once the palette is built.
    action.connect_activate({
        let acted = acted.clone();
        move |_, _| acted.set(Some((Instant::now(), super::cpu())))
    });
    // Each connected after GTK's own handler for its phase, so each marks the phase's end; a
    // phase a frame skips ends where the one before it did.
    let marks = Rc::new(Cell::new([Instant::now(); 3]));
    let mark = |i: usize| {
        let marks = marks.clone();
        move |_: &gdk::FrameClock| {
            let mut m = marks.get();
            m[i..].fill(Instant::now());
            marks.set(m);
        }
    };
    let cpu = Rc::new(Cell::new(0));
    clock.connect_before_paint({
        let (cpu, mark) = (cpu.clone(), mark(0));
        move |clock| {
            cpu.set(super::cpu());
            mark(clock);
        }
    });
    clock.connect_layout(mark(1));
    clock.connect_paint(mark(2));
    clock.connect_after_paint({
        let (app, frames, marks) = (app.clone(), frames.clone(), marks.clone());
        move |_| {
            let cpu_ms = (super::cpu() - cpu.get()) as f64 / 1e6;
            let window = app.window.upcast_ref::<gtk::Widget>();
            let content = app.window.visible_dialog().and_then(|d| d.child());
            // The rows the list has made, which a list view keeps to at most 200.
            let rows = content.as_ref().map_or(0, |c| {
                let list = find_widget(c, &|w| w.is::<gtk::ListView>());
                list.map_or(0, |list| list.observe_children().n_items())
            });
            let open = content.filter(|c| c.width() > 0).and_then(|c| {
                let scale = c.compute_bounds(window)?.width() as f64 / c.width() as f64;
                let mut opacity = 1.0;
                let mut at = Some(c);
                while let Some(w) = at.filter(|w| w != window) {
                    opacity *= w.opacity();
                    at = w.parent();
                }
                Some((scale, opacity))
            });
            let [began, l, p] = marks.get();
            frames.borrow_mut().push(Frame {
                began,
                phases: [l, p],
                cpu_ms,
                open,
                rows,
            });
        }
    });
    let app = app.clone();
    glib::spawn_future_local(async move {
        glib::timeout_future(Duration::from_millis(1500)).await;
        super::git::xtest("move 700 450; focus").await;
        for round in 1..=2 * rounds {
            if round == rounds + 1 {
                let t = Instant::now();
                until("opening", "reconciled", 300_000, || app.reconciled.get()).await;
                println!("bench opening reconciled_ms={:.0}", ms_since(t));
            }
            let indexing = !app.reconciled.get();
            frames.borrow_mut().clear();
            key.set(None);
            acted.set(None);
            let cpu = super::cpu();
            super::git::xtest_now("key ctrl+r").await;
            glib::timeout_future(Duration::from_millis(1200)).await;
            let cpu_ms = (super::cpu() - cpu) as f64 / 1e6;
            // The key's own stamp, or the action's where the shortcut took the key first.
            let (Some(acted), key) = (acted.get(), key.get()) else {
                println!("bench opening {round} no_action");
                return bench_quit(&app);
            };
            let ((key, key_cpu), (acted, acted_cpu)) = (key.unwrap_or(acted), acted);
            let ms = |t: Instant| t.saturating_duration_since(key).as_secs_f64() * 1e3;
            let frames = frames.take();
            let shown: Vec<&Frame> = frames.iter().filter(|f| f.phases[1] > key).collect();
            let first = shown
                .iter()
                .position(|f| f.open.is_some_and(|(_, o)| o > 0.0));
            let settled = shown.iter().rposition(|f| f.moving()).map_or(0, |i| i + 1);
            let (Some(first), Some(last)) = (first, shown.get(settled)) else {
                println!("bench opening {round} unsettled frames={}", shown.len());
                return bench_quit(&app);
            };
            let opening = &shown[..=settled];
            let worst_gap = std::iter::once(key)
                .chain(opening.iter().map(|f| f.phases[1]))
                .collect::<Vec<_>>()
                .windows(2)
                .map(|w| (w[1] - w[0]).as_secs_f64() * 1e3)
                .fold(0.0, f64::max);
            println!(
                "bench opening {round} indexing={indexing} action_ms={:.1} action_cpu_ms={:.1} \
                 first_ms={:.1} first_scale={:.3} settled_ms={:.1} frames={} \
                 worst_gap_ms={worst_gap:.1} cpu_ms={cpu_ms:.1} rows={}/{}",
                ms(acted),
                (acted_cpu - key_cpu) as f64 / 1e6,
                ms(shown[first].phases[1]),
                shown[first].open.map_or(0.0, |(scale, _)| scale),
                ms(last.phases[1]),
                settled + 1 - first,
                shown[first].rows,
                shown.last().map_or(0, |f| f.rows),
            );
            for frame in opening {
                let [l, p] = frame.ms();
                let (scale, opacity) = frame.open.unwrap_or_default();
                println!(
                    "bench opening_frame {round} {:.1} layout={l:.1} paint={p:.1} cpu={:.1} \
                     rows={} scale={scale:.3} opacity={opacity:.2}",
                    ms(frame.phases[1]),
                    frame.cpu_ms,
                    frame.rows,
                );
            }
            if let Some(dialog) = app.window.visible_dialog() {
                dialog.force_close();
            }
            glib::timeout_future(Duration::from_millis(1000)).await;
        }
        bench_quit(&app);
    });
}

/// `ACCENT_BENCH_SWITCHER=forget` puts three of the vault's folders in the recent list, opens Open
/// Recent and presses Delete through XTEST on the first row: with the entry empty, with a query
/// typed and the caret before its end, and with the query selected. Then End and Home in the empty
/// entry, which move the highlight, and with `a` typed, which move the caret. `bench forget <case>
/// text=<the entry's> caret=<its position> row=<the highlight> recent=<vaults in the list>` as it
/// opens and after each, where only the empty entry's Delete forgets a vault.
pub(super) fn bench_forget(app: &Rc<App>) {
    for name in ["alpha", "beta", "gamma"] {
        let dir = app.root().join(name);
        let _ = std::fs::create_dir_all(&dir);
        app.config.borrow_mut().touch_recent(&dir);
    }
    let app = app.clone();
    glib::spawn_future_local(async move {
        glib::timeout_future(Duration::from_millis(1500)).await;
        super::git::xtest("move 700 450; focus").await;
        let _ = WidgetExt::activate_action(&app.window, "win.open-recent", None);
        let find = |is: &dyn Fn(&gtk::Widget) -> bool| {
            find_widget(app.window.visible_dialog()?.upcast_ref(), is)
        };
        let palette = || {
            let entry = find(&|w| w.is::<gtk::SearchEntry>() && w.is_mapped())?;
            let list = find(&|w| w.is::<gtk::ListView>()).and_downcast::<gtk::ListView>()?;
            let selection = list.model().and_downcast::<gtk::SingleSelection>()?;
            Some((entry.downcast::<gtk::SearchEntry>().ok()?, selection))
        };
        let Some((entry, selection)) = until("forget", "palette", 5000, palette).await else {
            return bench_quit(&app);
        };
        for (case, keys) in [
            ("open", ""),
            ("empty", "key Delete"),
            ("typed", "type be; key Left; key Delete"),
            ("selected", "key ctrl+a; key Delete"),
            ("end", "key End"),
            ("home", "key Home"),
            ("end_text", "type a; key Left; key End"),
            ("home_text", "key Home"),
        ] {
            if !keys.is_empty() {
                super::git::xtest(keys).await;
            }
            println!(
                "bench forget {case} text={:?} caret={} row={} recent={}",
                entry.text(),
                entry.position(),
                selection.selected(),
                app.config.borrow().recent_vaults.len()
            );
        }
        bench_quit(&app);
    });
}

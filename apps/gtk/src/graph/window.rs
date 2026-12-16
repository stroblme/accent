//! The Graph tab in the window: Show Graph and the tab's actions, asking the vault what it shows
//! and landing each answer, a click opening a file beside the graph or growing it, and following
//! the vault's changes.

use super::*;

impl App {
    /// Show Graph (`Ctrl+Shift+M`): from the graph back to the file in front, as Toggle Preview
    /// goes back to its note; else to the graph, opened right of the tab in front if there is
    /// none, and a local one started again around the file in front where it does not hold that.
    /// The whole vault's is only shown: one it does not hold is an orphan, or a kind it hides.
    pub(crate) fn show_graph(self: &Rc<Self>) {
        if self.vault().is_none() {
            return self.needs_vault("show the graph");
        }
        if matches!(self.active_doc(), Some(Doc::Graph(_))) {
            if let Some((page, _)) = self.graph_front() {
                self.reveal_page(&page);
                if let Some(pane) = self.pane_of(&page) {
                    self.focus_document(&pane);
                }
            }
            return;
        }
        let graph = match self.graphs().into_iter().next() {
            Some(graph) => {
                let front = self.graph_front().map(|(_, key)| key);
                let local = graph.started.get() && !graph.all.get();
                if let Some(front) = front.filter(|key| local && !graph.holds(key)) {
                    graph.view.graph_mut().roots = vec![front];
                    self.query_graph(&graph, Ask::Fresh);
                    self.save_session_soon();
                }
                graph
            }
            None => self.open_graph(Opened::Kept),
        };
        self.reveal_page(&graph.page);
        if let Some(pane) = self.pane_of(&graph.page) {
            self.focus_document(&pane);
        }
    }

    /// Open the graph's tab right of the tab in front, in its pane, as Toggle Preview opens a
    /// preview; a restored one goes where the session put it. It is seeded once on screen, with
    /// the whole vault, a restored one with what the session kept (user decision 2026-11-24).
    pub(crate) fn open_graph(self: &Rc<Self>, how: Opened) -> Rc<GraphTab> {
        let view = GraphView::new();
        // What the vault's session keeps of the graph, taken before anything saves it again.
        let saved = (self.vault().map(|vault| vault.session().graph)).unwrap_or_default();
        let (lower, upper, step) = SPREAD;
        let spread = gtk::Adjustment::new(saved.spread.0.into(), lower, upper, step, step, 0.0);
        view.set_spread(Spread(spread.value() as f32));
        view.set_arrows(saved.arrows);
        // A restored graph comes back around the files it was around, one opened afresh around
        // the file in front.
        let kept = match how {
            Opened::Restored => saved.roots,
            _ => Vec::new(),
        };
        // In a box its menus hang from: a popover on the canvas itself would be allocated by a
        // widget with no layout manager (DESIGN.md, States).
        let host = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let canvas = gtk::Overlay::builder().child(&view).build();
        canvas.add_overlay(&menu_button(&spread, &host, &view));
        host.append(&canvas);
        let holder = loading::holder_after(GRACE);
        loading::put(&holder, &host);
        let empty = widgets::status_page(
            ICON,
            "No File Open",
            "Open a file to see what it links to, or show the whole vault.",
        );
        let all = gtk::Button::builder()
            .label("Show Whole Vault")
            .action_name("win.graph-all")
            .halign(gtk::Align::Center)
            .css_classes(["pill"])
            .build();
        empty.set_child(Some(&all));
        holder.add_named(&empty, Some(EMPTY));
        let page = match how {
            Opened::Restored => self.tabs_for(KEY).append(&holder),
            _ => {
                let pane = self.pane();
                let pages = pane.pages();
                let selected = pane.tabs.selected_page();
                let at = pages.iter().position(|p| Some(p) == selected.as_ref());
                let pinned = pages.iter().filter(|p| self.is_pinned(p)).count();
                let at = at.map_or(pages.len(), |at| rendered::beside(at, pinned));
                pane.tabs.insert(&holder, at as i32)
            }
        };
        page.set_title("Graph");
        page.set_icon(Some(&gio::ThemedIcon::new(ICON)));
        let graph = Rc::new(GraphTab {
            page,
            holder,
            view,
            all: Cell::new(how != Opened::Restored || saved.all),
            shown: Cell::new(saved.shown),
            spread,
            asking: RefCell::default(),
            asked: Cell::new(0),
            started: Cell::new(false),
            kept: RefCell::new(kept),
            refresh: widgets::Debounce::new(REFRESH),
            finding: RefCell::default(),
            found: Cell::new(0),
            #[cfg(feature = "bench")]
            find_answered: Cell::new(0),
            answered: Cell::new(0),
            #[cfg(feature = "bench")]
            landing_ms: Cell::new(0.0),
            #[cfg(feature = "bench")]
            landed_at: Cell::new(None),
            #[cfg(feature = "bench")]
            diff_ms: Cell::new(0.0),
            #[cfg(feature = "bench")]
            questions: Cell::new(0),
        });
        graph.describe();
        let weak = Rc::downgrade(&graph);
        graph.view.connect_open(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move |i, keep| {
                if let Some(graph) = weak.upgrade() {
                    app.graph_activate(&graph, i, keep);
                }
            }
        ));
        // Typing over the canvas opens its pane's find bar on what is typed: the key goes on to
        // the bar's entry, which composes it as it would have.
        let weak = Rc::downgrade(&graph);
        graph.view.connect_typed(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move |keys| {
                let pane = weak.upgrade().and_then(|graph| app.pane_of(&graph.page));
                if let Some(pane) = pane {
                    pane.find.open_typed(keys);
                }
            }
        ));
        graph.view.connect_zoomed(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move || app.refresh_zoom()
        ));
        let weak = Rc::downgrade(&graph);
        graph.spread.connect_value_changed(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move |spread| {
                if let Some(graph) = weak.upgrade() {
                    graph.view.set_spread(Spread(spread.value() as f32));
                    app.save_session_soon();
                }
            }
        ));
        // Its menu, anywhere on the canvas.
        let menu = gtk::GestureClick::builder()
            .button(gdk::BUTTON_SECONDARY)
            .build();
        let view = graph.view.clone();
        menu.connect_pressed(glib::clone!(
            #[weak]
            host,
            #[weak]
            view,
            move |menu, _, x, y| {
                menu.set_state(gtk::EventSequenceState::Claimed);
                let anchor = gdk::Rectangle::new(x as i32, y as i32, 1, 1);
                popup(&host, &graph_menu(), anchor, &view);
            }
        ));
        host.add_controller(menu);
        graph.holder.connect_map(glib::clone!(
            #[weak(rename_to = app)]
            self,
            #[weak]
            graph,
            move |_| app.start_graph(&graph)
        ));
        // The first page of an empty pane is on screen as it is added, before the handler was.
        if graph.holder.is_mapped() {
            self.start_graph(&graph);
        }
        self.docs.borrow_mut().push(Doc::Graph(graph.clone()));
        self.select_new_page(&graph.page, how);
        self.mark_opened(&graph.page, how);
        self.save_session_soon();
        graph
    }

    /// The graph came on screen for the first time: seeded with the files a restored graph was
    /// around, else with the file in front, once a restore under way has put the session's tabs
    /// back, that file among them. Again, it asks what changed in the vault while it was hidden.
    fn start_graph(self: &Rc<Self>, graph: &Rc<GraphTab>) {
        if graph.started.get() {
            let stale = std::mem::take(&mut graph.asking.borrow_mut().stale);
            if stale {
                graph.describe();
                self.query_graph(graph, Ask::Again);
            }
            return;
        }
        let (app, weak) = (Rc::downgrade(self), Rc::downgrade(graph));
        let restored = move || {
            if let (Some(app), Some(graph)) = (app.upgrade(), weak.upgrade())
                && graph.holder.is_mapped()
            {
                app.start_graph(&graph);
            }
        };
        if self.after_restore(restored) {
            return;
        }
        graph.started.set(true);
        let front = self.graph_front().map(|(_, key)| key);
        graph.view.set_front(front.clone());
        let kept = graph.kept.take();
        graph.view.graph_mut().roots = match kept.is_empty() {
            true => front.into_iter().collect(),
            false => kept,
        };
        self.sync_graph_actions();
        self.query_graph(graph, Ask::Fresh);
    }

    /// The graph's menu commands, over the graph in front: Reset Graph back to the whole vault,
    /// as Show Graph opens it, Show Whole Vault, unchecked around the file in front, the toggles
    /// of what is shown, and Show Arrows, which asks the vault nothing.
    pub(crate) fn graph_action(self: &Rc<Self>, name: &str) {
        let Some(graph) = self.active_doc().and_then(|doc| doc.graph().cloned()) else {
            return;
        };
        if name == "graph-arrows" {
            graph.view.set_arrows(!graph.view.arrows());
            self.sync_graph_actions();
            self.save_session_soon();
            return;
        }
        let mut shown = graph.shown.get();
        let ask = match name {
            "graph-reset" => {
                graph.all.set(true);
                Ask::Fresh
            }
            "graph-all" => {
                let all = !graph.all.get();
                graph.all.set(all);
                // The whole vault's graph grows no roots as the file in front changes, so those
                // it kept are stale by now.
                if !all {
                    let front = self.graph_front().map(|(_, key)| key);
                    graph.view.graph_mut().roots = front.into_iter().collect();
                }
                Ask::Fresh
            }
            "graph-unresolved" => {
                shown.unresolved = !shown.unresolved;
                Ask::Again
            }
            "graph-tags" => {
                shown.tags = !shown.tags;
                Ask::Again
            }
            "graph-images" => {
                shown.images = !shown.images;
                Ask::Again
            }
            "graph-orphans" => {
                shown.orphans = !shown.orphans;
                Ask::Again
            }
            _ => return,
        };
        graph.shown.set(shown);
        graph.describe();
        self.query_graph(&graph, ask);
        self.sync_graph_actions();
        self.sync_applicable();
        self.save_session_soon();
    }

    /// The graph menu's checks follow the graph in front.
    pub(crate) fn sync_graph_actions(&self) {
        let saved = (self
            .active_doc()
            .and_then(|doc| doc.graph().map(|g| g.saved())))
        .unwrap_or_default();
        let shown = saved.shown;
        for (name, on) in [
            ("graph-all", saved.all),
            ("graph-unresolved", shown.unresolved),
            ("graph-tags", shown.tags),
            ("graph-images", shown.images),
            ("graph-orphans", shown.orphans),
            ("graph-arrows", saved.arrows),
        ] {
            let action = self.window.lookup_action(name);
            if let Some(action) = action.and_downcast::<gio::SimpleAction>() {
                action.set_state(&on.to_variant());
            }
        }
    }

    /// Ask the vault for what `graph` shows, off the main loop, and show the answer as `ask`
    /// says: at once, or once the question on its way is answered ([`Asking`]).
    fn query_graph(self: &Rc<Self>, graph: &Rc<GraphTab>, ask: Ask) {
        if self.vault().is_none() {
            return;
        }
        let asked = graph.asked.get() + 1;
        graph.asked.set(asked);
        if !graph.all.get() && graph.view.graph().roots.is_empty() {
            graph.asking.borrow_mut().waiting = None;
            graph.show_empty();
            graph.describe();
            return;
        }
        // A graph started afresh is kept until the answer lands, and gives way to the loading
        // page if that takes a while, as an open does.
        if ask == Ask::Fresh && loading::shown(&graph.holder) {
            let weak = Rc::downgrade(graph);
            glib::timeout_add_local_once(GRACE, move || {
                let waiting =
                    |g: &Rc<GraphTab>| g.answered.get() < asked && loading::shown(&g.holder);
                if let Some(graph) = weak.upgrade().filter(waiting) {
                    #[cfg(feature = "bench")]
                    loading::SHOWN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    graph.holder.set_visible_child_name(loading::LOADING);
                }
            });
        }
        let now = graph.asking.borrow_mut().ask(ask);
        if let Some(ask) = now {
            self.send_graph_query(graph, ask);
        }
    }

    /// Put the question for what `graph` shows now on its way, and once it is answered show the
    /// answer, or ask the question that waited for it instead.
    fn send_graph_query(self: &Rc<Self>, graph: &Rc<GraphTab>, ask: Ask) {
        let Some(vault) = self.vault().cloned() else {
            *graph.asking.borrow_mut() = Asking::default();
            return;
        };
        let (all, shown) = (graph.all.get(), graph.shown.get());
        let roots = graph.view.graph().roots.clone();
        let asked = graph.asked.get();
        // The answer is diffed beside the query, against the graph shown now, or against none
        // for a fresh start, which empties the graph as it lands.
        let snapshot = match ask {
            Ask::Fresh => (0, Vec::new()),
            _ => graph.view.graph().snapshot(),
        };
        let near = match &ask {
            Ask::Grow(key) => Some(key.clone()),
            Ask::Fresh | Ask::Again => None,
        };
        #[cfg(feature = "bench")]
        graph.questions.set(graph.questions.get() + 1);
        let (app, weak) = (Rc::downgrade(self), Rc::downgrade(graph));
        glib::spawn_future_local(async move {
            let answer = work::off_thread("graph", move || {
                let part = match all {
                    true => vault.graph_all(shown),
                    false => vault.graph_around(&roots, shown),
                };
                part.map(|part| model::Ready::new(snapshot, part, near.as_deref()))
            })
            .await;
            let (Some(app), Some(graph)) = (app.upgrade(), weak.upgrade()) else {
                return;
            };
            let next = graph.asking.borrow_mut().answered();
            if let Some(next) = next {
                return app.send_graph_query(&graph, next);
            }
            // The empty page went up meanwhile.
            if graph.asked.get() != asked {
                return;
            }
            graph.answered.set(asked);
            match answer {
                Some(Ok(ready)) => app.land_graph(&graph, ready, &ask),
                Some(Err(why)) => app.graph_failed(&graph, &why.to_string()),
                None => app.graph_failed(&graph, "the worker stopped"),
            }
        });
    }

    /// The vault's answer: what changed shown, the canvas up if it was not. Made ready against
    /// a graph that has changed since, by a rename say, it is diffed again here.
    fn land_graph(self: &Rc<Self>, graph: &Rc<GraphTab>, ready: model::Ready, ask: &Ask) {
        #[cfg(feature = "bench")]
        let t = std::time::Instant::now();
        #[cfg(feature = "bench")]
        if graph.landed_at.get().is_none() {
            graph.landed_at.set(Some(t));
        }
        if *ask == Ask::Fresh {
            graph.view.restart();
        }
        let near = match ask {
            Ask::Grow(key) => Some(key.as_str()),
            Ask::Fresh | Ask::Again => None,
        };
        #[cfg(feature = "bench")]
        let d = std::time::Instant::now();
        let (changes, next) = match ready.version == graph.view.graph().version() {
            true => (ready.changes, Some(ready.graph)),
            false => (graph.view.graph().changes(&ready.part, near), None),
        };
        #[cfg(feature = "bench")]
        graph
            .diff_ms
            .set(graph.diff_ms.get() + d.elapsed().as_secs_f64() * 1000.0);
        graph.view.apply(&changes, next);
        loading::show(&graph.holder);
        graph.describe();
        self.refind_graph(graph);
        if matches!(self.active_doc(), Some(Doc::Graph(_))) {
            self.sync_status();
        }
        #[cfg(feature = "bench")]
        graph
            .landing_ms
            .set(graph.landing_ms.get() + t.elapsed().as_secs_f64() * 1000.0);
    }

    /// The answer did not come: a graph on screen stays as it is, a first one says why.
    fn graph_failed(self: &Rc<Self>, graph: &Rc<GraphTab>, why: &str) {
        if loading::shown(&graph.holder) {
            tracing::warn!("graph: {why}");
            return;
        }
        let weak = Rc::downgrade(graph);
        let app = Rc::downgrade(self);
        let retry = move || {
            if let (Some(app), Some(graph)) = (app.upgrade(), weak.upgrade()) {
                loading::again(&graph.holder);
                app.query_graph(&graph, Ask::Fresh);
            }
        };
        loading::failed(
            &graph.holder,
            "Cannot Show Graph",
            &loading::sentence(why),
            retry,
        );
    }

    /// A press on node `i`: a file opens beside the graph, and the graph grows by its
    /// neighbours; a tag grows it by its files; a ghost offers New File with its path typed in,
    /// as following its link does, and once written it is a file in the ghost's place.
    fn graph_activate(self: &Rc<Self>, graph: &Rc<GraphTab>, i: usize, keep: bool) {
        let Some(node) = graph.view.graph().nodes.get(i).cloned() else {
            return;
        };
        match node.kind {
            NodeKind::File(_) => {
                self.open_from_graph(graph, &node.key, keep);
                self.grow_graph(graph, &node.key);
            }
            NodeKind::Tag => self.grow_graph(graph, &node.key),
            // Cancelling says nothing, as following the link does.
            NodeKind::Missing if !keep => {
                if let Some(ops) = self.ops() {
                    fileops::new_linked_note(ops, &node.key);
                }
            }
            NodeKind::Missing => {}
        }
    }

    /// The graph grown by `key` as a click grows it, without the file opening.
    #[cfg(feature = "bench")]
    pub(crate) fn bench_grow(self: &Rc<Self>, graph: &Rc<GraphTab>, key: &str) {
        self.grow_graph(graph, key);
    }

    /// Add `key` to the roots, so its neighbours join the graph beside it. The whole vault's
    /// graph has nothing to add.
    fn grow_graph(self: &Rc<Self>, graph: &Rc<GraphTab>, key: &str) {
        let grew = {
            let mut shown = graph.view.graph_mut();
            let new = !graph.all.get() && !shown.roots.iter().any(|r| r == key);
            if new {
                shown.roots.push(key.to_string());
            }
            new
        };
        if grew {
            graph.describe();
            self.query_graph(graph, Ask::Grow(key.to_string()));
            self.save_session_soon();
        }
    }

    /// Open `rel` beside `graph`, as the preview of the most recently used other pane, so a walk
    /// down the graph leaves one tab there; in a window of one pane, in a pane split off to the
    /// graph's right. Open in another pane already, it is brought to the front there, and open
    /// behind the graph, it moves over. A single press leaves the keyboard where it was, on the
    /// graph as on a row of the Files tree or in the find bar a step was made in; `keep`, a
    /// double click, keeps the tab and gives it the keyboard.
    pub(crate) fn open_from_graph(self: &Rc<Self>, graph: &GraphTab, rel: &str, keep: bool) {
        let Some(home) = self.pane_of(&graph.page) else {
            return;
        };
        let had = self.focused().map(|w| w.downgrade());
        let other = (self.window_order().iter())
            .filter_map(|page| self.pane_of(page))
            .find(|pane| !Rc::ptr_eq(pane, &home));
        let open = (self.doc_for(rel).map(|doc| doc.page().clone())).or_else(|| self.editing(rel));
        match (open, other) {
            (Some(page), _) if self.pane_of(&page).is_some_and(|p| !Rc::ptr_eq(&p, &home)) => {
                if let Some(pane) = self.pane_of(&page) {
                    let already = pane.tabs.selected_page().as_ref() == Some(&page);
                    pane.tabs.set_selected_page(&page);
                    // In front there already, picking it notifies nothing, so it is made the
                    // file in front here, as a pick makes it, and the side panes follow it.
                    if already {
                        pane.touch(&page);
                        self.sync_active();
                    }
                }
            }
            // Pinned where it is, it is shown there.
            (Some(page), _) if self.is_pinned(&page) => return self.reveal_page(&page),
            (Some(page), Some(other)) => {
                home.tabs
                    .transfer_page(&page, &other.tabs, other.tabs.n_pages());
                other.tabs.set_selected_page(&page);
            }
            (Some(page), None) => self.split_page(&home, Side::Right, &page),
            (None, Some(other)) => {
                self.pending.place(rel, &other);
                self.open_preview(rel);
            }
            (None, None) => {
                let pane = self.split_beside(&home, Side::Right);
                self.pending.place(rel, &pane);
                self.open_preview(rel);
                // Not opened after all, and said why: the pane stands empty.
                if pane.tabs.n_pages() == 0 {
                    self.close_pane(&pane);
                }
            }
        }
        let landed =
            (self.doc_for(rel).map(|doc| doc.page().clone())).or_else(|| self.editing(rel));
        match (keep, landed) {
            (true, Some(page)) => {
                self.promote(&page);
                self.reveal_page(&page);
                if let Some(pane) = self.pane_of(&page) {
                    self.focus_document(&pane);
                }
            }
            (true, None) => self.pending.keep(rel),
            (false, _) => {
                if self.set_active_pane(&home) {
                    self.sync_active();
                }
                // The file opened is the one in front now, which the accent follows.
                self.sync_graphs();
                // After any focus a split queued, which an idle of its own hands over.
                let view = graph.view.downgrade();
                glib::idle_add_local_once(move || {
                    let had = had.and_then(|w| w.upgrade()).filter(|w| w.is_mapped());
                    match had {
                        // The find bar's query stays as it was, not selected whole.
                        Some(had) => match had.downcast_ref::<gtk::Text>() {
                            Some(text) => text.grab_focus_without_selecting(),
                            None => had.grab_focus(),
                        },
                        None => view.upgrade().is_some_and(|view| view.grab_focus()),
                    };
                });
            }
        }
    }

    /// The file the graph is around: of the window's tabs, most recently used first, the first
    /// that is a vault file, a preview tab's note and a terminal editor's file among them, and
    /// the tab holding it.
    pub(crate) fn graph_front(&self) -> Option<(adw::TabPage, String)> {
        self.window_order().into_iter().find_map(|page| {
            let doc = self.doc_for_page(&page)?;
            let key = rendered::note_for(doc)?.file()?;
            (!doc::is_loose_key(&key)).then_some((page, key))
        })
    }

    /// The graph in front of `pane`, if that is one.
    pub(crate) fn graph_of(&self, pane: &Pane) -> Option<Rc<GraphTab>> {
        self.doc_of(pane)?.graph().cloned()
    }

    /// The window's graph, in a list as the other kinds are.
    pub(crate) fn graphs(&self) -> Vec<Rc<GraphTab>> {
        self.docs
            .borrow()
            .iter()
            .filter_map(|d| d.graph().cloned())
            .collect()
    }

    /// The graph's accent follows the file in front, without changing what it shows.
    pub(crate) fn sync_graphs(&self) {
        let graphs = self.graphs();
        if graphs.is_empty() {
            return;
        }
        let front = self.graph_front().map(|(_, key)| key);
        for graph in graphs {
            graph.view.set_front(front.clone());
        }
    }

    /// The vault changed: a file renamed keeps its node under its new name, a root deleted is no
    /// root, the session keeping the roots so changed, and each graph asks again [`REFRESH`] after
    /// the last change, a ghost whose note was written turning into it in place.
    pub(crate) fn graphs_follow(self: &Rc<Self>, event: &Event) {
        for graph in self.graphs().iter().filter(|g| g.started.get()) {
            let roots = graph.view.graph().roots.clone();
            match event {
                Event::FileRenamed { from, to } => graph.view.rename(from, to),
                Event::FileRemoved(rel) => graph.view.graph_mut().forget(rel),
                _ => {}
            }
            if graph.view.graph().roots != roots {
                self.save_session_soon();
            }
            self.refresh_graph_soon(graph);
        }
    }

    /// Ask again after [`REFRESH`], as the vault changed: an own save emits no event.
    pub(crate) fn refresh_graphs_soon(self: &Rc<Self>) {
        for graph in self.graphs().iter().filter(|g| g.started.get()) {
            self.refresh_graph_soon(graph);
        }
    }

    /// Hidden behind another tab, the graph asks once it is shown again ([`App::start_graph`]).
    fn refresh_graph_soon(self: &Rc<Self>, graph: &Rc<GraphTab>) {
        let (app, weak) = (Rc::downgrade(self), Rc::downgrade(graph));
        graph.refresh.call(move || {
            let (Some(app), Some(graph)) = (app.upgrade(), weak.upgrade()) else {
                return;
            };
            if !graph.holder.is_mapped() {
                graph.asking.borrow_mut().stale = true;
                return;
            }
            graph.describe();
            app.query_graph(&graph, Ask::Again);
        });
    }

    /// Lay the graphs' names out again in a new style.
    pub(crate) fn restyle_graphs(&self) {
        for graph in self.graphs() {
            graph.view.restyle();
        }
    }
}

//! A find, replace and go-to-line bar for each pane.
//!
//! Pane ownership lets split documents keep separate queries, modes and visibility. The
//! revealed row pushes the document down instead of covering it.
//!
//! A [`Finder`] owns the query state, matches and caret moves of one text view; the bar owns
//! widgets and retargets on tab switches and as the keyboard moves between a comparison's
//! columns, keeping the old query. Presentation mode searches the rendered preview through
//! [`PreviewOp`], keeping the bar independent of `App`.

use crate::editor::{Finder, Found, Tab};
use crate::recall::{self, QUERIES, REPLACEMENTS};
use accent_core::search::Options;
use adw::prelude::*;
use gtk::{gdk, glib};
use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;

pub(crate) mod window;

/// Shared text labels for case, whole-word and regex toggles.
/// Adwaita has no suitable glyphs; Aa, Word and .* follow familiar editor conventions.
pub const TOGGLES: [(&str, &str); 3] = [
    ("Aa", "Match Case"),
    ("Word", "Match Whole Word"),
    (".*", "Use Regular Expression"),
];

/// A flat text toggle, the look every query toggle has.
pub fn toggle((label, tooltip): (&str, &str)) -> gtk::ToggleButton {
    let button = gtk::ToggleButton::builder()
        .label(label)
        .tooltip_text(tooltip)
        .build();
    button.add_css_class("flat");
    button
}

/// What three toggles made from [`TOGGLES`] say, in that order.
pub fn options([case, word, regex]: [&gtk::ToggleButton; 3]) -> Options {
    Options {
        case: case.is_active(),
        word: word.is_active(),
        regex: regex.is_active(),
    }
}

/// What the bar wants done to what it searches instead of a buffer: the rendered preview while
/// presentation mode is on, a PDF or a notebook.
pub enum PreviewOp {
    /// A query, and the toggles: Match Case and Match Whole Word, Regular Expression being a
    /// buffer's and a notebook's alone.
    Find(String, Options),
    Next,
    Previous,
    Clear,
    /// Show a line or page; `commit` records only confirmed jumps, avoiding one history entry per typed digit.
    Line {
        line: u32,
        commit: bool,
    },
    /// Replace the current match, or `all` of them: a notebook's alone, the rest being read only.
    Replace {
        with: String,
        all: bool,
    },
}

/// What a pane shows, which decides where its bar's find and go-to are addressed: everything but
/// a buffer answers them itself, through [`PreviewOp`].
#[derive(Clone, Copy)]
pub enum Shown {
    /// The pane's editor, searched as a buffer, or nothing the bar can search.
    Buffer,
    /// The rendered preview: a preview tab, or a note presented.
    Rendered,
    /// A PDF, counted in pages, which pdfium matches by words alone, so Regular Expression is
    /// hidden over it.
    Pdf { pages: usize },
    /// A diagram, counted in pages.
    Diagram { pages: usize },
    /// A notebook, counted in cells, matched as a buffer is and replaced in where its cells can
    /// be rewritten, which a presented one's cannot.
    Notebook { cells: usize, rewritable: bool },
    /// The graph, which reads the Search pane's ranked query, so none of the toggles means
    /// anything over it.
    Graph,
}

/// Pane-local window operations supplied as closures so find/mod.rs remains independent of App.
pub struct Wiring {
    /// What the pane shows, asked afresh each time: a tab switch or presentation changes it.
    pub shown: Box<dyn Fn() -> Shown>,
    /// The one-line selection of what is looked at instead of a buffer, the query on opening as
    /// a buffer's is.
    pub selected: Box<dyn Fn() -> Option<String>>,
    pub preview: Box<dyn Fn(PreviewOp)>,
    /// Record where the reader is in this pane, so Back returns to where the search started.
    pub mark: Box<dyn Fn()>,
    /// What takes the keyboard back from the bar where no editor is searched: the document the
    /// pane shows, or the rendered note presented over it.
    pub keyboard: Box<dyn Fn() -> Option<gtk::Widget>>,
}

/// Which row the bar shows, and whether the replace controls come with it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Find,
    Replace,
    Goto,
}

/// The pane's text tab, for Go to Line, and its line-count handler, disconnected on retargeting
/// to avoid accumulating handlers.
type Watch = (Rc<Tab>, glib::SignalHandlerId);

pub struct Bar {
    bar: gtk::SearchBar,
    rows: gtk::Stack,
    query: gtk::SearchEntry,
    /// This bar's own [`TOGGLES`]. The bar's rather than the tab's or the Search pane's: each bar
    /// keeps what it was set to.
    toggles: [gtk::ToggleButton; 3],
    replace: gtk::Entry,
    replace_row: gtk::Box,
    matches: gtk::Label,
    line: gtk::Entry,
    lines: gtk::Label,
    /// The tab whose lines Go to Line counts, and what is watching it.
    target: RefCell<Option<Watch>>,
    /// The text being searched: the tab's editor, a comparison's column the keyboard is in or a
    /// staged change's pane.
    searched: RefCell<Option<Rc<Finder>>>,
    /// Whether the replace row was asked for, which it is shown for over what can be rewritten.
    replacing: Cell<bool>,
    /// Programmatically set query awaiting its delayed search-changed signal.
    /// Distinguish sidebar jumps from user searches so query sync cannot repaint all matches or move the caret.
    synced: RefCell<Option<String>>,
    /// Set while the bar itself moves the caret, so the resulting count notification does not
    /// walk the label back to the value it had before the jump.
    busy: Cell<bool>,
    /// Whether this find run recorded its start.
    /// Record once for searches, steps and committed jumps; reset on open/close so F3 with a closed bar also works.
    marked: Cell<bool>,
    wiring: OnceCell<Wiring>,
}

/// The 1-based line and column a `line[:column]` entry names, or `None` for anything else.
/// A missing or unparsable column is the start of the line.
pub fn goto_target(text: &str) -> Option<(i32, i32)> {
    let text = text.trim();
    let (line, column) = match text.split_once(':') {
        Some((l, c)) => (l, c.trim().parse().unwrap_or(1)),
        None => (text, 1),
    };
    Some((line.trim().parse().ok()?, column))
}

/// Hide `bar` once it has slid shut. Its revealer, its one child, slides vertically and so keeps
/// claiming the row's full width while closed, which would hold the pane at that width.
fn hide_once_closed(bar: &gtk::SearchBar) {
    let Some(revealer) = bar.first_child().and_downcast::<gtk::Revealer>() else {
        return;
    };
    revealer.connect_child_revealed_notify(glib::clone!(
        #[weak]
        bar,
        move |revealer| {
            if !revealer.is_child_revealed() && !bar.is_search_mode() {
                bar.set_visible(false);
            }
        }
    ));
}

/// Hand the key `keys` holds to the widget with the keyboard where that is not on screen yet, to
/// which GTK sends no key: the bar's box as the bar slides in, whose revealer shows it only from
/// its second frame on, so a key typed a moment after the one that opened the bar is not lost.
/// GTK runs no key binding on a widget that is not mapped either (`gtkshortcutcontroller.c`), and
/// a box takes Enter, BackSpace, Delete, the arrows and Ctrl+V by its bindings, so a key the box
/// leaves goes to them here ([`run_binding`]).
fn to_unmapped_focus(keys: &gtk::EventControllerKey) -> glib::Propagation {
    let Some(bar) = keys.widget() else {
        return glib::Propagation::Proceed;
    };
    let focus = bar.root().and_then(|root| root.focus());
    match focus.filter(|focus| !focus.is_mapped()) {
        Some(focus) => {
            if !keys.forward(&focus)
                && let Some(event) = keys.current_event()
            {
                run_binding(&focus, &bar, &event);
            }
            glib::Propagation::Stop
        }
        None => glib::Propagation::Proceed,
    }
}

/// Run the key binding `event` triggers on `widget` or on an ancestor below `bar`, the box's own
/// `GtkText` and the entry round it, as their shortcut controllers would were they on screen.
fn run_binding(widget: &gtk::Widget, bar: &gtk::Widget, event: &gdk::Event) -> bool {
    let mut at = Some(widget.clone());
    while let Some(widget) = at.filter(|w| w != bar) {
        let controllers = widget.observe_controllers();
        // Each list says it holds plain objects, which is what they are iterated as.
        for controller in controllers.iter::<glib::Object>().flatten() {
            let Ok(shortcuts) = controller.downcast::<gtk::ShortcutController>() else {
                continue;
            };
            let shortcuts = shortcuts.iter::<glib::Object>().flatten();
            for shortcut in shortcuts.filter_map(|s| s.downcast::<gtk::Shortcut>().ok()) {
                let triggered = (shortcut.trigger())
                    .is_some_and(|t| t.trigger(event, false) == gdk::KeyMatch::Exact);
                let flags = gtk::ShortcutActionFlags::EXCLUSIVE;
                let arguments = shortcut.arguments();
                if triggered
                    && (shortcut.action())
                        .is_some_and(|action| action.activate(flags, &widget, arguments.as_ref()))
                {
                    return true;
                }
            }
        }
        at = widget.parent();
    }
    false
}

impl Bar {
    pub fn new() -> Rc<Bar> {
        let query = gtk::SearchEntry::builder()
            .placeholder_text("Find")
            .hexpand(true)
            .build();
        // The Search pane's toggles, in the same `.linked` group.
        let toggles = TOGGLES.map(toggle);
        let toggle_group = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        toggle_group.add_css_class("linked");
        for button in &toggles {
            toggle_group.append(button);
        }
        let matches = gtk::Label::builder().css_classes(["dimmed"]).build();
        // Up and down, not back and forward: the matches are places in a document that scrolls
        // vertically, which is the axis every other find bar names here (DESIGN.md, Iconography).
        let previous = gtk::Button::builder()
            .icon_name("go-up-symbolic")
            .tooltip_text("Find Previous")
            .build();
        let next = gtk::Button::builder()
            .icon_name("go-down-symbolic")
            .tooltip_text("Find Next")
            .build();

        let replace = gtk::Entry::builder()
            .placeholder_text("Replace")
            .hexpand(true)
            .build();
        recall::attach(&query, &QUERIES);
        recall::attach(&replace, &REPLACEMENTS);
        let replace_one = gtk::Button::with_label("Replace");
        let replace_all = gtk::Button::with_label("Replace All");

        // 6 px inside a control group, 12 px between the two rows (DESIGN.md, Spacing).
        let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        top.append(&query);
        top.append(&toggle_group);
        top.append(&matches);
        top.append(&previous);
        top.append(&next);

        let replace_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        replace_row.append(&replace);
        replace_row.append(&replace_one);
        replace_row.append(&replace_all);
        replace_row.set_visible(false);

        let find_rows = gtk::Box::new(gtk::Orientation::Vertical, 12);
        find_rows.append(&top);
        find_rows.append(&replace_row);

        let line = gtk::Entry::builder()
            .placeholder_text("Line[:column]")
            .input_purpose(gtk::InputPurpose::FreeForm)
            .hexpand(true)
            .build();
        let lines = gtk::Label::builder().css_classes(["dimmed"]).build();
        let goto_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        goto_row.append(&line);
        goto_row.append(&lines);

        // A stack rather than two bars: the two rows are the same control in two modes, and one
        // `GtkSearchBar` means one Escape, one close button and one reveal animation.
        let rows = gtk::Stack::new();
        rows.add_named(&find_rows, Some("find"));
        rows.add_named(&goto_row, Some("goto"));

        // No `connect_entry`: it would hand the reveal's focus to the find entry even when the
        // bar came up in go-to-line mode. Focus is taken explicitly in `open` instead.
        // Hidden while closed (`reveal`, `hide_once_closed`).
        let bar = gtk::SearchBar::builder()
            .show_close_button(true)
            .visible(false)
            .build();
        bar.set_child(Some(&rows));
        hide_once_closed(&bar);
        // On the note's own background, as the header above it is: Adwaita paints a search bar in
        // the header bar colour, which is the note's in light but a lighter band in dark.
        bar.add_css_class("accent-flat");

        let this = Rc::new(Bar {
            bar,
            rows,
            query: query.clone(),
            toggles: toggles.clone(),
            replace: replace.clone(),
            replace_row,
            matches,
            line: line.clone(),
            lines,
            target: RefCell::new(None),
            searched: RefCell::new(None),
            replacing: Cell::new(false),
            synced: RefCell::new(None),
            busy: Cell::new(false),
            marked: Cell::new(false),
            wiring: OnceCell::new(),
        });

        query.connect_search_changed(glib::clone!(
            #[weak(rename_to = bar)]
            this,
            move |entry| {
                let text = entry.text();
                // Put there by the tab rather than typed into: see [`Bar::synced`].
                let mine = {
                    let mut synced = bar.synced.borrow_mut();
                    match synced.as_deref() {
                        Some(written) if written == text.as_str() => {
                            *synced = None;
                            true
                        }
                        Some(_) if text.is_empty() => true,
                        _ => {
                            *synced = None;
                            false
                        }
                    }
                };
                if !mine {
                    bar.search(&text);
                }
            }
        ));
        query.connect_activate(glib::clone!(
            #[weak(rename_to = bar)]
            this,
            move |_| bar.step(true)
        ));
        // A toggle changes what the query means, so the query is asked again.
        for button in &toggles {
            button.connect_toggled(glib::clone!(
                #[weak(rename_to = bar)]
                this,
                move |_| bar.search(&bar.query.text())
            ));
        }
        next.connect_clicked(glib::clone!(
            #[weak(rename_to = bar)]
            this,
            move |_| bar.step(true)
        ));
        previous.connect_clicked(glib::clone!(
            #[weak(rename_to = bar)]
            this,
            move |_| bar.step(false)
        ));
        for button in [&replace_one, &replace_all] {
            let all = button == &replace_all;
            button.connect_clicked(glib::clone!(
                #[weak(rename_to = bar)]
                this,
                move |_| bar.replace(all)
            ));
        }
        replace.connect_activate(glib::clone!(
            #[weak(rename_to = bar)]
            this,
            move |_| bar.replace(false)
        ));

        line.connect_changed(glib::clone!(
            #[weak(rename_to = bar)]
            this,
            move |entry| bar.preview_line(&entry.text())
        ));
        line.connect_activate(glib::clone!(
            #[weak(rename_to = bar)]
            this,
            move |entry| {
                bar.jump(&entry.text());
                bar.close();
            }
        ));

        // Escape leaves the bar and puts the caret back where the user was typing. Capture phase,
        // because `GtkSearchEntry` binds Escape to `stop-search` and would eat it first — so
        // Escape always closes the bar rather than first clearing the query, which is what the
        // key is for here. The window carries the other half, for an Escape pressed with the
        // focus back in the document (`wire::dismiss`, from `wire_window`'s bubble-phase
        // controller). Shift+Enter in the query steps back, as in VS Code's find, since the
        // entry's `activate` takes Enter alone. It is caught here rather than on the query, which
        // gets no key while it is not on screen yet. Any other key goes on to the box with the
        // keyboard while that is not on screen ([`to_unmapped_focus`]).
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = bar)]
            this,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |keys, key, _, state| {
                let enter = matches!(
                    key,
                    gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter
                );
                let held = state & gtk::accelerator_get_default_mod_mask();
                let focus = bar.bar.root().and_then(|root| root.focus());
                match key {
                    gdk::Key::Escape => {
                        bar.close();
                        glib::Propagation::Stop
                    }
                    _ if enter
                        && held == gdk::ModifierType::SHIFT_MASK
                        && focus.is_some_and(|focus| focus.is_ancestor(&bar.query)) =>
                    {
                        bar.step(false);
                        glib::Propagation::Stop
                    }
                    _ => to_unmapped_focus(keys),
                }
            }
        ));
        this.bar.add_controller(keys);
        this.bar.connect_search_mode_enabled_notify(glib::clone!(
            #[weak(rename_to = bar)]
            this,
            move |widget| {
                if !widget.is_search_mode() {
                    // A query the bar is closed on was used, as one stepped through is.
                    if bar.rows.visible_child_name().as_deref() == Some("find") {
                        recall::remember(&QUERIES, &bar.query.text());
                    }
                    bar.clear();
                    bar.hand_back();
                }
            }
        ));
        this
    }

    pub fn widget(&self) -> &gtk::SearchBar {
        &self.bar
    }

    /// Whether the bar is up, which is one of the things that suspends the chrome fade.
    pub fn is_open(&self) -> bool {
        self.bar.is_search_mode()
    }

    pub fn wire(&self, wiring: Wiring) {
        let _ = self.wiring.set(wiring);
    }

    /// Point the bar at the pane's tab, whose lines Go to Line counts, and at `finder`, the text
    /// it searches. The old query stays for F3 and the old matches go: the keyboard has left them,
    /// for another tab or another column of a comparison.
    /// Disconnect only the old length handler so handlers cannot accumulate.
    pub fn retarget(self: &Rc<Self>, tab: Option<Rc<Tab>>, finder: Option<Rc<Finder>>) {
        if let Some((old, lines)) = self.target.borrow_mut().take() {
            old.buffer.disconnect(lines);
        }
        let old = self.searched.replace(finder.clone());
        if let Some(old) = old.filter(|old| finder.as_ref().is_none_or(|new| !Rc::ptr_eq(old, new)))
        {
            old.set_highlight(false);
        }
        self.sync_toggles();
        self.show_replace();
        self.set_matches_tooltip(None);
        if let Some(tab) = tab {
            let lines = tab.buffer.connect_changed(glib::clone!(
                #[weak(rename_to = bar)]
                self,
                move |_| bar.refresh_count()
            ));
            *self.target.borrow_mut() = Some((tab, lines));
        }
        let Some(finder) = finder else {
            return self.refresh_count();
        };
        // Set anew on every retarget rather than taken back on the way out: a tab dragged into
        // another pane is that pane's bar's from then on, whichever bar lets go of it last.
        finder.connect_found(glib::clone!(
            #[weak(rename_to = bar)]
            self,
            #[weak]
            finder,
            move |found| bar.found(&finder, found)
        ));
        if self.showing("find") {
            finder.set_options(self.options());
            finder.set_query(&self.query.text());
            finder.set_highlight(true);
        }
        self.refresh_matches();
        self.refresh_count();
    }

    /// Update the readout when the searched text rematches; update the entry only for a new
    /// query; search the tab's editor once the column searched has gone with its comparison.
    ///
    /// External query changes must reach the field so F3 agrees with it. Routine rematches must
    /// not overwrite text waiting for the entry's debounce. Skip equal text to avoid feedback,
    /// and ignore finders the bar no longer targets.
    fn found(self: &Rc<Self>, finder: &Rc<Finder>, found: Found) {
        if !self.finder().is_some_and(|mine| Rc::ptr_eq(&mine, finder)) {
            return;
        }
        match found {
            Found::Gone => {
                let tab = self.tab();
                let editor = tab.as_ref().map(|tab| tab.find.clone());
                return self.retarget(tab, editor);
            }
            Found::Query => {
                let text = finder.query();
                if self.query.text() != text {
                    *self.synced.borrow_mut() = Some(text.clone());
                    self.query.set_text(&text);
                }
            }
            Found::Again => {}
        }
        self.refresh_matches();
    }

    /// What this bar's toggles say.
    fn options(&self) -> Options {
        let [case, word, regex] = &self.toggles;
        options([case, word, regex])
    }

    /// Hide Regular Expression over a PDF, whose search is pdfium's and matches none, and every
    /// toggle over the graph, which reads the Search pane's query, each keeping its state.
    fn sync_toggles(&self) {
        let shown = self.shown();
        let pdf = matches!(shown, Shown::Pdf { .. });
        let ranked = matches!(shown, Shown::Graph);
        let [case, word, regex] = &self.toggles;
        let hidden = [(case, ranked), (word, ranked), (regex, pdf || ranked)];
        // The query takes its keyboard, which GTK would hand to the window's first control.
        if hidden.iter().any(|(t, hide)| *hide && t.has_focus()) {
            self.query.grab_focus();
        }
        for (toggle, hide) in hidden {
            toggle.set_visible(!hide);
        }
        if pdf {
            self.query.remove_css_class("error");
        }
    }

    /// Reveal the bar in `mode`, prefilled from the selection when there is one worth searching.
    /// Replace over such a selection starts in the replacement box, the query being given already.
    pub fn open(self: &Rc<Self>, mode: Mode) {
        self.marked.set(false);
        match mode {
            Mode::Goto => {
                self.rows.set_visible_child_name("goto");
                self.reveal();
                self.refresh_count();
                self.line.grab_focus();
                self.line.select_region(0, -1);
            }
            _ => {
                // From what is looked at: a note presented hides its editor's selection.
                let selected = match (self.presenting(), self.finder()) {
                    (false, Some(finder)) => finder.selected_query(),
                    _ => self.wiring.get().and_then(|w| (w.selected)()),
                };
                if let Some(selected) = &selected {
                    self.query.set_text(selected);
                }
                self.replacing.set(mode == Mode::Replace);
                let replacing = self.show_replace();
                self.sync_toggles();
                self.rows.set_visible_child_name("find");
                self.reveal();
                self.search(&self.query.text());
                let entry: &gtk::Editable = match replacing && selected.is_some() {
                    true => self.replace.upcast_ref(),
                    false => self.query.upcast_ref(),
                };
                entry.grab_focus();
                entry.select_region(0, -1);
            }
        }
    }

    /// Where the search started, recorded once per run of the bar, which is why every mover
    /// calls it and only the first of them does anything.
    fn mark_once(&self) {
        if self.marked.replace(true) {
            return;
        }
        if let Some(wiring) = self.wiring.get() {
            (wiring.mark)();
        }
    }

    /// Open on a key typed over a document with nothing to type into, the graph: the key starts
    /// a query of its own, the last one not searched again on the way, and goes on to the query's
    /// text, which takes it as typed there, a composed letter too, as a search entry's key capture
    /// forwards it (the entry itself would drop it).
    pub fn open_typed(self: &Rc<Self>, keys: &gtk::EventControllerKey) {
        self.query.set_text("");
        self.open(Mode::Find);
        if let Some(text) = self.query.delegate() {
            keys.forward(&text);
        }
    }

    /// Next or previous match. Works with the bar closed too, which is what F3 is for.
    pub fn step(self: &Rc<Self>, forward: bool) {
        self.mark_once();
        recall::remember(&QUERIES, &self.query.text());
        if self.presenting() {
            return self.to_preview(match forward {
                true => PreviewOp::Next,
                false => PreviewOp::Previous,
            });
        }
        let Some(finder) = self.finder() else { return };
        self.busy.set(true);
        finder.step(forward, false);
        self.busy.set(false);
        self.show_matches(&finder);
    }

    /// The readout, said in the caller's own words: the PDF reader and the preview both count
    /// their own matches and say "3 of 12", which the bar has no way to work out for them. A
    /// query that does not compile, or the graph's that cannot be read, marks the box, as in a
    /// buffer.
    pub fn set_matches_text(&self, text: &str) {
        self.matches.set_text(text);
        self.set_invalid(text == "Invalid pattern" || text == "Invalid query");
    }

    /// Why the query cannot be read, said in the readout's tooltip, or none.
    pub fn set_matches_tooltip(&self, why: Option<&str>) {
        self.matches.set_tooltip_text(why);
    }

    /// Mark the query box as not compiling.
    pub fn set_invalid(&self, on: bool) {
        match on {
            true => self.query.add_css_class("error"),
            false => self.query.remove_css_class("error"),
        }
    }

    /// Search again for what the box says, if the bar is up on its find row: for a notebook come
    /// to the front, which keeps a query of its own rather than taking the bar's as a tab does.
    pub fn research(&self) {
        if self.showing("find") {
            self.to_preview(PreviewOp::Find(
                self.query.text().to_string(),
                self.options(),
            ));
        }
    }

    /// Shown first, so the bar is in the window and slides down rather than appearing at once.
    fn reveal(&self) {
        self.bar.set_visible(true);
        self.bar.set_search_mode(true);
    }

    /// Put the bar away and give the document the keyboard back. Public because Escape reaches it
    /// from outside the bar too.
    pub fn close(&self) {
        self.marked.set(false);
        self.bar.set_search_mode(false);
        // The editor is behind the preview while one is presented, and focusing a hidden view is
        // giving the keyboard to nothing the reader can see.
        if let (false, Some(finder)) = (self.presenting(), self.finder()) {
            finder.view().grab_focus();
        }
    }

    /// Hand the keyboard on as the bar goes, by Return, Escape or its close button, where it was
    /// in the bar: to the editor searched, else to what the pane shows. Once the bar is hidden GTK
    /// would give it to a widget outside the pane, where no document's keys reach.
    fn hand_back(&self) {
        let focus = self.bar.root().and_then(|root| root.focus());
        if !focus.is_some_and(|focus| focus.is_ancestor(&self.bar)) {
            return;
        }
        let target = match (self.presenting(), self.finder()) {
            (false, Some(finder)) => Some(finder.view().clone().upcast()),
            _ => self.wiring.get().and_then(|w| (w.keyboard)()),
        };
        if let Some(target) = target {
            target.grab_focus();
        }
    }

    // --- internals -------------------------------------------------------------------------

    fn tab(&self) -> Option<Rc<Tab>> {
        self.target.borrow().as_ref().map(|(tab, ..)| tab.clone())
    }

    /// The text the bar searches, if it searches a buffer.
    pub(crate) fn finder(&self) -> Option<Rc<Finder>> {
        self.searched.borrow().clone()
    }

    fn shown(&self) -> Shown {
        self.wiring.get().map_or(Shown::Buffer, |w| (w.shown)())
    }

    /// Whether something other than this pane's editor is what the user is looking at, so find
    /// and go-to are addressed there instead.
    fn presenting(&self) -> bool {
        !matches!(self.shown(), Shown::Buffer)
    }

    /// Whether what the bar searches can be replaced in: an editable buffer, not a comparison's
    /// read-only column, or a notebook not presented.
    fn rewritable(&self) -> bool {
        match self.shown() {
            Shown::Buffer => self
                .finder()
                .is_some_and(|finder| finder.view().is_editable()),
            Shown::Notebook { rewritable, .. } => rewritable,
            _ => false,
        }
    }

    /// Show the replace row if it was asked for and what the bar searches can be rewritten, and
    /// say whether it is shown. It is not offered over the rest, where it would quietly do nothing.
    fn show_replace(&self) -> bool {
        let shown = self.replacing.get() && self.rewritable();
        self.replace_row.set_visible(shown);
        shown
    }

    /// Whether the bar is up on the `"find"` or the `"goto"` row.
    fn showing(&self, row: &str) -> bool {
        self.is_open() && self.rows.visible_child_name().as_deref() == Some(row)
    }

    fn to_preview(&self, op: PreviewOp) {
        if let Some(wiring) = self.wiring.get() {
            (wiring.preview)(op);
        }
    }

    fn search(self: &Rc<Self>, text: &str) {
        self.mark_once();
        self.sync_toggles();
        if self.presenting() {
            return self.to_preview(PreviewOp::Find(text.to_string(), self.options()));
        }
        let Some(finder) = self.finder() else { return };
        // What the two boxes have selected, to put back below. The query box says `search-changed`
        // after a delay, so this runs a moment *after* Ctrl+F or Ctrl+H over an open bar has
        // selected the whole of one of them — and the step below moves the document's caret, which
        // takes that selection with it. The select-all used to flash and go, leaving the reader
        // appending to the old query rather than typing over it.
        let boxes: [&gtk::Editable; 2] = [self.query.upcast_ref(), self.replace.upcast_ref()];
        let selected = boxes.map(|entry| entry.selection_bounds());
        self.busy.set(true);
        finder.set_options(self.options());
        finder.set_query(text);
        finder.set_highlight(true);
        // From the current match, not past it: typing must not walk through the document.
        finder.step(true, true);
        self.busy.set(false);
        for (entry, bounds) in boxes.into_iter().zip(selected) {
            if let Some((start, end)) = bounds {
                entry.select_region(start, end);
            }
        }
        self.show_matches(&finder);
    }

    fn replace(self: &Rc<Self>, all: bool) {
        // A rendered preview and a PDF are read-only: Ctrl+H reaches neither, and the row that
        // asks for one is hidden while either is presented. A notebook replaces in its cells.
        if !self.rewritable() {
            return;
        }
        let with = self.replace.text();
        recall::remember(&QUERIES, &self.query.text());
        recall::remember(&REPLACEMENTS, &with);
        let Some(finder) = self.finder() else {
            let with = with.to_string();
            return self.to_preview(PreviewOp::Replace { with, all });
        };
        self.busy.set(true);
        match all {
            true => finder.replace_all(&with),
            false => finder.replace_current(&with),
        }
        self.busy.set(false);
        self.show_matches(&finder);
    }

    fn refresh_matches(&self) {
        if self.busy.get() {
            return;
        }
        match self.finder() {
            Some(finder) => self.show_matches(&finder),
            None => self.matches.set_text(""),
        }
    }

    /// The readout for `finder`, and the query box marked as the Search pane marks its own when
    /// the query does not compile. Not while presenting, where what is searched says so itself.
    fn show_matches(&self, finder: &Finder) {
        self.matches.set_text(&finder.label());
        match finder.invalid() && !self.presenting() {
            true => self.query.add_css_class("error"),
            false => self.query.remove_css_class("error"),
        }
    }

    /// The go-to row's "of N lines", read again whenever it can have changed while the row is up:
    /// on opening it, on every edit, when another tab comes to the front, and when a PDF finishes
    /// opening.
    pub fn refresh_count(&self) {
        if !self.showing("goto") {
            return;
        }
        // A PDF is counted in pages, a notebook in cells and everything else in lines, and the
        // row says so in both places: a "Line[:column]" prompt over a page count is nonsense.
        let (label, placeholder) = match self.shown() {
            Shown::Notebook { cells, .. } => (format!("of {cells} cells"), "Cell"),
            Shown::Pdf { pages } | Shown::Diagram { pages } => {
                (format!("of {pages} pages"), "Page")
            }
            _ => {
                let count = self.tab().map(|tab| tab.line_count()).unwrap_or(0);
                (format!("of {count} lines"), "Line[:column]")
            }
        };
        self.lines.set_text(&label);
        self.line.set_placeholder_text(Some(placeholder));
    }

    fn preview_line(&self, text: &str) {
        let Some((line, _)) = goto_target(text) else {
            // The box emptied, or says something that is not a line: nothing is being pointed at,
            // so nothing stays painted.
            if let Some(tab) = self.tab() {
                tab.clear_reveal();
            }
            return;
        };
        match self.presenting() {
            true => self.to_preview(PreviewOp::Line {
                line: line.max(1) as u32,
                commit: false,
            }),
            false => {
                if let Some(tab) = self.tab() {
                    tab.show_line(line);
                    // The same paint a search hit leaves, and the same one this line's Return
                    // will leave: scrolling a line into view says nothing about which of the ones
                    // on screen it is. `show_line` has opened whatever folded it first.
                    tab.reveal_line(line);
                }
            }
        }
    }

    fn jump(&self, text: &str) {
        let Some((line, column)) = goto_target(text) else {
            return;
        };
        self.mark_once();
        match self.presenting() {
            true => self.to_preview(PreviewOp::Line {
                line: line.max(1) as u32,
                commit: true,
            }),
            false => {
                if let Some(tab) = self.tab() {
                    tab.goto_line(line, column);
                    // The whole line, because the line is the place that was asked for: a column
                    // narrows where the caret lands, not what the reader was looking for.
                    tab.reveal_line(line);
                }
            }
        }
    }

    /// What the query box says, which a step over the graph reads before the box has said it
    /// changed.
    pub fn query_text(&self) -> String {
        self.query.text().to_string()
    }

    /// The query box itself, to type into and to read what is selected in. Only
    /// `ACCENT_BENCH_FIND` touches it.
    #[cfg(feature = "bench")]
    pub fn query_box(&self) -> &gtk::SearchEntry {
        &self.query
    }

    /// The three toggles, for `ACCENT_BENCH_FIND=options` to set.
    #[cfg(feature = "bench")]
    pub fn toggles(&self) -> &[gtk::ToggleButton; 3] {
        &self.toggles
    }

    /// The readout and whether the query box is marked invalid, for the same drill.
    #[cfg(feature = "bench")]
    pub fn readout(&self) -> (String, bool) {
        (
            self.matches.text().to_string(),
            self.query.has_css_class("error"),
        )
    }

    /// Replace All, as its button presses it, for `ACCENT_BENCH_FIND=options`.
    #[cfg(feature = "bench")]
    pub fn press_replace_all(self: &Rc<Self>) {
        self.replace(true);
    }

    /// The replacement box, for the same reason as [`Bar::query_box`].
    #[cfg(feature = "bench")]
    pub fn replace_box(&self) -> &gtk::Entry {
        &self.replace
    }

    /// The go-to box, so a drill can type a line number into it. Only `ACCENT_BENCH_REVEAL`
    /// touches it.
    #[cfg(feature = "bench")]
    pub fn line_box(&self) -> &gtk::Entry {
        &self.line
    }

    /// The bar went away: drop the match highlight on both possible targets.
    fn clear(&self) {
        if let Some(finder) = self.finder() {
            finder.set_highlight(false);
        }
        self.to_preview(PreviewOp::Clear);
        self.matches.set_text("");
        self.query.remove_css_class("error");
    }
}

#[cfg(test)]
mod tests {
    use super::goto_target;

    #[test]
    fn a_goto_entry_reads_line_and_optional_column() {
        assert_eq!(goto_target("42"), Some((42, 1)));
        assert_eq!(goto_target(" 42 "), Some((42, 1)));
        assert_eq!(goto_target("42:7"), Some((42, 7)));
        assert_eq!(
            goto_target("42:"),
            Some((42, 1)),
            "a bare colon is column 1"
        );
        assert_eq!(goto_target(""), None);
        assert_eq!(goto_target("x"), None);
    }
}

//! Host comparisons of non-file texts, such as staged changes and commits, in their own tabs.
//! `diff.rs` provides the comparison widget, `diagram::compare` a diagram's drawing, and
//! `notebook::reader` a commit's notebook alone.

use gtk::glib;
use sourceview5::prelude::*;
use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;

use crate::diagram::compare::Compare as Drawing;
use crate::diff::{self, Compare, Side, pane};
use crate::editor::{self, Finder, Flavour};
use crate::notebook::NotebookTab;
use accent_core::notebook::Notebook;

/// Builds the notebook viewer a notebook's version is shown alone in, in a frame of the tab's
/// page, wired to the window (`App::adopt_notebook_reader`).
type Reader = dyn Fn(Notebook, &adw::TabPage, &adw::Bin) -> Option<Rc<NotebookTab>>;

/// Tab for a comparison of non-file texts. It carries the font provider that an editor
/// would otherwise supply to both panes.
pub struct DiffTab {
    pub page: adw::TabPage,
    key: String,
    compare: Rc<Compare>,
    /// Both panes' views. They take the page's margins from the zoom here, having no editor
    /// beside them for the comparison to copy them from.
    views: [sourceview5::View; 2],
    /// What the find bar searches in each pane, the old one first.
    finders: [Rc<Finder>; 2],
    /// The right column's title row, which Show Changes goes in.
    header: gtk::Box,
    /// The comparison, or the right text alone once Show Changes is let go.
    stack: gtk::Stack,
    /// The page's child, which shows the loading page until the comparison is in
    /// ([`DiffTab::show`]).
    holder: gtk::Stack,
    /// The file name behind the comparison, which picks its language.
    file: String,
    /// Show Changes, once [`DiffTab::offer_alone`] has put it in: down while the comparison is
    /// shown.
    changes: OnceCell<gtk::ToggleButton>,
    /// The right text alone, built the first time Show Changes is let go.
    alone: OnceCell<Alone>,
    /// The right version alone in the notebook viewer, in place of its text, built the first time
    /// Show Changes is let go: `None` where it does not read as a notebook.
    notebook: OnceCell<Option<NotebookAlone>>,
    reader: RefCell<Option<Box<Reader>>>,
    /// A diagram's two versions drawn, shown while Show Drawing is down.
    drawing: Option<Rc<Drawing>>,
    /// A diagram's texts, put in the comparison on first asking: the tab opens on the drawing, and
    /// a large diagram would be diffed and laid as text for nothing.
    unread: RefCell<Option<(String, String)>>,
    /// Show Drawing at the end of the drawing's title row, down as the tab opens, which a twin in
    /// each other face's follows.
    drawn: Option<gtk::ToggleButton>,
    flavour: Flavour,
    name: String,
    font: RefCell<Option<gtk::CssProvider>>,
    /// The zoom, Column Width and Line Numbers the text alone is shown with, as a text tab is.
    zoom: Cell<f64>,
    column: Cell<u32>,
    numbers: Cell<bool>,
}

/// The right text alone, as its own tab would show it: one read-only column, capped at the
/// Column Width and numbered as Line Numbers says.
struct Alone {
    root: gtk::Box,
    view: sourceview5::View,
    buffer: sourceview5::Buffer,
    numbers: sourceview5::GutterRenderer,
    clamp: adw::ClampScrollable,
    /// Reports the width the column is capped from (`editor::clamped`).
    width: gtk::DrawingArea,
    finder: Rc<Finder>,
    /// Show Changes in this column's title row, the comparison's own being out of sight.
    changes: gtk::ToggleButton,
    /// Show Drawing beside it, for a diagram's.
    drawn: Option<gtk::ToggleButton>,
    /// The line the right column had at its top, which this one is scrolled to.
    top: gtk::TextMark,
}

/// A notebook's version alone, read only in the notebook viewer, as its own tab would draw it.
struct NotebookAlone {
    root: gtk::Box,
    tab: Rc<NotebookTab>,
    /// Show Changes in its title row, as the text alone has it.
    changes: gtk::ToggleButton,
}

impl DiffTab {
    /// `old` and `new` are (title, text), shown once [`DiffTab::show`] says so. `key` is what the
    /// tab is keyed by, see `App::open_diff`; the file name behind it picks the language and the
    /// flavour.
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        tabs: &adw::TabView,
        key: &str,
        file: &str,
        title: &str,
        flavour: Flavour,
        old: (&str, &str),
        new: (&str, &str),
        font: Option<&str>,
        zoom: f64,
    ) -> Rc<DiffTab> {
        let holder = crate::loading::holder();
        let page = tabs.append(&holder);
        page.set_title(title);
        page.set_icon(Some(&gtk::gio::ThemedIcon::new("view-dual-symbolic")));
        Self::build(page, holder, key, file, flavour, old, new, font, zoom)
    }

    /// The tab built again from `old` and `new` in its page, as a comparison of them opens: one
    /// put up before its texts were read (`App::hold_diff`).
    pub fn rebuild(
        &self,
        old: (&str, &str),
        new: (&str, &str),
        font: Option<&str>,
        zoom: f64,
    ) -> Rc<DiffTab> {
        let (page, holder) = (self.page.clone(), self.holder.clone());
        Self::build(
            page,
            holder,
            &self.key,
            &self.file,
            self.flavour,
            old,
            new,
            font,
            zoom,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn build(
        page: adw::TabPage,
        holder: gtk::Stack,
        key: &str,
        file: &str,
        flavour: Flavour,
        old: (&str, &str),
        new: (&str, &str),
        font: Option<&str>,
        zoom: f64,
    ) -> Rc<DiffTab> {
        let name = editor::next_view_name();
        let texts = (old.1.to_string(), new.1.to_string());
        let drawing = draws(file, old.1, new.1).then(|| Drawing::new(old.0, new.0));
        let language = match flavour {
            Flavour::Code => editor::language_for(file, new.1),
            _ => None,
        };
        let unread = drawing.as_ref().map(|_| texts.clone());
        let (old_text, new_text) = match unread {
            Some(_) => ("", ""),
            None => (old.1, new.1),
        };
        let old = pane(old.0, flavour, old_text, &name, language.as_ref());
        let new = pane(new.0, flavour, new_text, &name, language.as_ref());
        let views = [old.view.clone(), new.view.clone()];
        let finders = [old.finder.clone(), new.finder.clone()];
        let header = new.header.clone();
        let compare = Compare::new(old, new, None, false);
        let stack = gtk::Stack::new();
        stack.add_child(compare.widget());
        let drawn = drawing.as_ref().map(|drawing| {
            let drawn = drawing_toggle();
            drawing.header().append(&drawn);
            header.append(&twin(&drawn));
            stack.add_child(drawing.widget());
            stack.set_visible_child(drawing.widget());
            drawn
        });
        crate::loading::put(&holder, &stack);
        let tab = Rc::new(DiffTab {
            page,
            key: key.to_string(),
            compare,
            views,
            finders,
            header,
            stack,
            holder,
            file: file.to_string(),
            changes: OnceCell::new(),
            alone: OnceCell::new(),
            notebook: OnceCell::new(),
            reader: RefCell::default(),
            drawing,
            unread: RefCell::new(unread),
            drawn,
            flavour,
            name,
            font: RefCell::new(None),
            zoom: Cell::new(zoom),
            column: Cell::default(),
            numbers: Cell::default(),
        });
        tab.set_font(font, zoom);
        if let (Some(drawing), Some(drawn)) = (&tab.drawing, &tab.drawn) {
            let weak = Rc::downgrade(&tab);
            drawn.connect_toggled(move |drawn| {
                if let Some(tab) = weak.upgrade() {
                    tab.show_drawing(drawn.is_active());
                }
            });
            drawing.restyle();
            tab.draw(&texts.0, &texts.1);
        }
        tab
    }

    /// Draw `old` and `new`, or leave the XML comparison shown where they cannot be drawn, Show
    /// Drawing saying why.
    fn draw(self: &Rc<Self>, old: &str, new: &str) {
        let (Some(drawing), Some(drawn)) = (&self.drawing, &self.drawn) else {
            return;
        };
        let drawn = drawn.downgrade();
        drawing.set_texts(old, new, move |read| {
            let Some(drawn) = drawn.upgrade() else {
                return;
            };
            drawn.set_sensitive(read.is_ok());
            match read {
                Ok(()) => drawn.set_tooltip_text(Some("Show Drawing")),
                Err(why) => {
                    drawn.set_tooltip_text(Some(&format!("Cannot draw this comparison: {why}")));
                    drawn.set_active(false);
                }
            }
        });
    }

    pub fn key(&self) -> String {
        self.key.clone()
    }

    /// The file the comparison is of.
    pub fn file(&self) -> &str {
        &self.file
    }

    /// Put Show Changes at the end of the right column's title row, down: letting it go shows the
    /// right text alone, as its own tab would show it. For a text that never changes, a file as a
    /// commit left it: the text alone is not read again with the comparison.
    pub fn offer_alone(self: &Rc<Self>) {
        if self.changes.get().is_some() {
            return;
        }
        let changes = changes_toggle();
        self.header.append(&changes);
        if let Some(drawing) = &self.drawing {
            drawing.header().append(&twin(&changes));
        }
        let weak = Rc::downgrade(self);
        changes.connect_toggled(move |changes| {
            if let Some(tab) = weak.upgrade() {
                tab.show_changes(changes.is_active());
            }
        });
        let _ = self.changes.set(changes);
    }

    /// Whether Show Changes is down, where the tab offers it.
    pub fn changes_shown(&self) -> Option<bool> {
        self.changes.get().map(|changes| changes.is_active())
    }

    /// Show Changes from the palette: the toggle pressed, or let go.
    pub fn toggle_changes(&self) {
        if let Some(changes) = self.changes.get() {
            changes.set_active(!changes.is_active());
        }
    }

    /// The comparison, or what the version on the right is alone: the drawing marked or not, or
    /// the right text alone.
    fn show_changes(self: &Rc<Self>, on: bool) {
        match self.drawing() {
            Some(drawing) => drawing.set_alone(!on),
            None => self.show_text(on),
        }
    }

    /// The drawing, as Show Changes has it, or the texts.
    fn show_drawing(self: &Rc<Self>, on: bool) {
        let changes = self.changes.get().is_none_or(|c| c.is_active());
        let Some(drawing) = self.drawing.as_ref().filter(|_| on) else {
            return self.show_text(changes);
        };
        let focused = self.focused();
        drawing.set_alone(!changes);
        self.stack.set_visible_child(drawing.widget());
        if focused {
            self.key_target().grab_focus();
        }
    }

    /// Whether the keyboard is in the tab.
    fn focused(&self) -> bool {
        self.stack
            .state_flags()
            .contains(gtk::StateFlags::FOCUS_WITHIN)
    }

    /// The text comparison, or the right text alone from where the right column is. The keyboard
    /// goes along with it if it was in the tab, the face it was in being out of sight now.
    fn show_text(self: &Rc<Self>, on: bool) {
        if let Some((old, new)) = self.unread.take() {
            self.compare.fill(&old, &new);
        }
        let focused = self.focused();
        if on {
            self.stack.set_visible_child(self.compare.widget());
        } else if let Some(notebook) = self.notebook_alone() {
            self.stack.set_visible_child(&notebook.root);
        } else {
            let alone = self.alone();
            let top = alone.follow(&self.views[1]);
            self.stack.set_visible_child(&alone.root);
            alone.scroll_to(top);
        }
        if focused {
            self.key_target().grab_focus();
        }
    }

    /// The right text alone, built on first asking: a commit's tab opens as the comparison, and
    /// a large file would be styled twice for nothing.
    fn alone(self: &Rc<Self>) -> &Alone {
        if let Some(alone) = self.alone.get() {
            return alone;
        }
        let right = &self.views[1];
        let shown = right.buffer();
        let text = shown.text(&shown.start_iter(), &shown.end_iter(), true);
        let language = shown
            .downcast_ref::<sourceview5::Buffer>()
            .and_then(|b| b.language());
        let (view, buffer, numbers) =
            editor::companion(self.flavour, &text, &self.name, language.as_ref());
        numbers.set_visible(self.numbers.get());
        editor::set_margins(&view, self.zoom.get());
        view.set_tab_width(right.tab_width());
        view.set_wrap_mode(right.wrap_mode());
        // The markup's tints are mixed from the theme's foreground, which a view has only once it
        // is mapped, and a heading's markers hang in the font it has then: styled again on every
        // showing, as the comparison styles its columns.
        let flavour = self.flavour;
        view.connect_map(move |view| {
            if let Some(buffer) = view.buffer().downcast_ref::<sourceview5::Buffer>() {
                editor::restyle_companion(flavour, buffer, view);
            }
        });
        let editor::Clamped {
            clamp,
            width,
            overlay,
            ..
        } = editor::clamped(&view);
        let weak = Rc::downgrade(self);
        width.connect_resize(move |_, _, _| {
            if let Some(tab) = weak.upgrade() {
                tab.cap();
            }
        });
        let (root, changes, drawn) = self.face(&overlay);
        let top = buffer.create_mark(None, &buffer.start_iter(), true);
        let finder = Finder::new(&view, &buffer);
        let alone = self.alone.get_or_init(|| Alone {
            root,
            view,
            buffer,
            numbers,
            clamp,
            width,
            finder,
            changes,
            drawn,
            top,
        });
        self.cap();
        alone
    }

    /// The right version alone in the notebook viewer, built on first asking where its text reads
    /// as a notebook (the drawing's precedent for a diagram), the viewer opening at its top.
    fn notebook_alone(&self) -> Option<&NotebookAlone> {
        let built = self.notebook.get_or_init(|| {
            let shown = self.views[1].buffer();
            let text = shown.text(&shown.start_iter(), &shown.end_iter(), true);
            if !accent_core::path::holds_notebook(&self.file, &text) {
                return None;
            }
            let notebook = accent_core::notebook::read(&self.file, &text).ok()?;
            let frame = adw::Bin::builder().vexpand(true).build();
            let tab = (self.reader.borrow().as_ref()?)(notebook, &self.page, &frame)?;
            let (root, changes, _) = self.face(&frame);
            Some(NotebookAlone { root, tab, changes })
        });
        built.as_ref()
    }

    /// The notebook viewer, once a notebook's version has been shown alone in it.
    pub fn notebook_face(&self) -> Option<Rc<NotebookTab>> {
        let built = self.notebook.get()?.as_ref()?;
        Some(built.tab.clone())
    }

    /// The notebook viewer, while it is what the tab shows.
    pub fn notebook(&self) -> Option<Rc<NotebookTab>> {
        let built = self.notebook.get()?.as_ref()?;
        let shown = self.stack.visible_child();
        (shown.as_ref() == Some(built.root.upcast_ref())).then(|| built.tab.clone())
    }

    /// What builds the notebook viewer a notebook's version is shown alone in.
    pub fn set_reader(&self, reader: Box<Reader>) {
        self.reader.replace(Some(reader));
    }

    /// `content` under a title row of its own in the tab's stack, for a face that Show Changes
    /// let go shows: the row names the tab and carries a Show Changes pressed and let go with the
    /// comparison's, and for a diagram Show Drawing's twin.
    fn face(
        &self,
        content: &impl IsA<gtk::Widget>,
    ) -> (gtk::Box, gtk::ToggleButton, Option<gtk::ToggleButton>) {
        let changes = changes_toggle();
        if let Some(shown) = self.changes.get() {
            shown
                .bind_property("active", &changes, "active")
                .bidirectional()
                .sync_create()
                .build();
        }
        let drawn = self.drawn.as_ref().map(twin);
        let header = diff::header(&self.page.title(), drawn.as_ref().map(|d| d.upcast_ref()));
        header.append(&changes);
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&header);
        root.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        root.append(content);
        self.stack.add_child(&root);
        (root, changes, drawn)
    }

    /// The text alone capped as a text tab caps its column, at its width now.
    fn cap(&self) {
        if let Some(alone) = self.alone.get() {
            let max = editor::column_max(alone.width.width(), self.column.get(), self.zoom.get());
            editor::cap_column(&alone.clamp, max);
        }
    }

    /// Every view the tab has: both panes, and the text alone once it has been shown.
    fn all_views(&self) -> impl Iterator<Item = &sourceview5::View> {
        self.views.iter().chain(self.alone.get().map(|a| &a.view))
    }

    /// The text alone, while it is what the tab shows.
    fn shown_alone(&self) -> Option<&Alone> {
        let shown = self.stack.visible_child();
        self.alone
            .get()
            .filter(|a| shown.as_ref() == Some(a.root.upcast_ref()))
    }

    /// The font and the page at `zoom`, as `Tab::set_font` sets them for an editor.
    pub fn set_font(&self, font: Option<&str>, zoom: f64) {
        self.zoom.set(zoom);
        for view in self.all_views() {
            editor::set_margins(view, zoom);
        }
        editor::install_font(&self.font, self.flavour, font, zoom, &self.name);
        for view in self.all_views() {
            editor::refont(view);
        }
        self.cap();
        // Heading markers hang in the left margin and are measured in the font, so they are
        // measured again once the font has reached the views, as `Tab::rehang` does.
        let compare = Rc::downgrade(&self.compare);
        let alone = self
            .alone
            .get()
            .map(|a| (a.buffer.clone(), a.view.downgrade()));
        let flavour = self.flavour;
        glib::idle_add_local_once(move || {
            if let Some(compare) = compare.upgrade() {
                compare.restyle();
            }
            if let Some((buffer, view)) = alone
                && let Some(view) = view.upgrade()
            {
                editor::rehang_companion(flavour, &buffer, &view);
            }
        });
    }

    pub fn restyle(&self) {
        self.compare.restyle();
        if let Some(drawing) = &self.drawing {
            drawing.restyle();
        }
        if let Some(alone) = self.alone.get() {
            editor::restyle_companion(self.flavour, &alone.buffer, &alone.view);
        }
    }

    /// The Indent Width preference: how many columns a tab takes in both panes, as in a text tab.
    pub fn set_indent_width(&self, columns: u32) {
        for view in self.all_views() {
            view.set_tab_width(columns);
        }
    }

    /// The Column Width and Line Numbers preferences, which the text alone takes as a text tab
    /// does.
    pub fn set_page(&self, column: u32, numbers: bool) {
        self.column.set(column);
        self.numbers.set(numbers);
        if let Some(alone) = self.alone.get() {
            alone.numbers.set_visible(numbers);
        }
        self.cap();
    }

    /// Alt+Z: both panes unwrapped, or wrapped again, together.
    pub fn toggle_wrap(&self) {
        let mode = editor::toggled_wrap(self.views[1].wrap_mode());
        for view in self.all_views() {
            view.set_wrap_mode(mode);
        }
    }

    /// Both texts again, after what they compare has moved.
    pub fn set_texts(self: &Rc<Self>, old: &str, new: &str) {
        if self.unread.borrow().is_some() {
            self.unread
                .replace(Some((old.to_string(), new.to_string())));
        } else {
            self.compare.set_side(Side::Old, old);
            self.compare.set_side(Side::New, new);
        }
        self.draw(old, new);
    }

    /// The comparison, in place of the loading page.
    pub fn show(&self) {
        crate::loading::show(&self.holder);
    }

    /// Whether the comparison is shown ([`DiffTab::show`]).
    pub fn filled(&self) -> bool {
        crate::loading::shown(&self.holder)
    }

    /// Whether the tab still waits for its texts, neither shown nor failed.
    pub fn waiting(&self) -> bool {
        crate::loading::waiting(&self.holder)
    }

    /// The texts could not be read for `why`: say so in the tab, with Retry running `retry`.
    pub fn fail(&self, why: &str, retry: impl Fn() + 'static) {
        crate::loading::fail(&self.holder, &self.page.title(), why, retry);
    }

    /// Back from the failure page to the loading page, the texts asked for again.
    pub fn again(&self) {
        crate::loading::again(&self.holder);
    }

    pub fn comparison(&self) -> &Rc<Compare> {
        &self.compare
    }

    /// The buttons that fade with the chrome: the comparison's, the drawing's, and Show Changes
    /// and Show Drawing over the text alone.
    pub fn controls(&self) -> Vec<gtk::Widget> {
        let mut controls = self.compare.controls();
        controls.extend(self.drawing.iter().flat_map(|d| d.controls()));
        if let Some(alone) = self.alone.get() {
            controls.push(alone.changes.clone().upcast());
            controls.extend(alone.drawn.clone().map(Cast::upcast));
        }
        if let Some(Some(notebook)) = self.notebook.get() {
            controls.push(notebook.changes.clone().upcast());
        }
        controls
    }

    /// Whether Show Drawing is down, where the tab offers it and the versions could be drawn.
    pub fn drawing_shown(&self) -> Option<bool> {
        let drawn = self.drawn.as_ref().filter(|d| d.is_sensitive());
        drawn.map(|d| d.is_active())
    }

    /// Show Drawing from the palette: the toggle pressed, or let go.
    pub fn toggle_drawing(&self) {
        if let Some(drawn) = self.drawn.as_ref().filter(|d| d.is_sensitive()) {
            drawn.set_active(!drawn.is_active());
        }
    }

    /// The drawing, while it is what the tab shows.
    pub fn drawing(&self) -> Option<&Rc<Drawing>> {
        let shown = self.stack.visible_child();
        let shown = |d: &&Rc<Drawing>| shown.as_ref() == Some(d.widget().upcast_ref());
        self.drawing.as_ref().filter(shown)
    }

    /// Tell `f` each time Show Drawing is pressed or let go, and each time the drawing's zoom
    /// changes: the status bar's zoom readout follows the face shown.
    pub fn connect_drawing(&self, f: impl Fn() + 'static) {
        let f = Rc::new(f);
        if let (Some(drawing), Some(drawn)) = (&self.drawing, &self.drawn) {
            let g = f.clone();
            drawn.connect_toggled(move |_| g());
            drawing.connect_zoom(move || f());
        }
    }

    /// The drawing, for its pictures.
    pub fn drawing_face(&self) -> Option<&Rc<Drawing>> {
        self.drawing.as_ref()
    }

    /// Whether the texts are in the comparison, which a diagram's are only once asked for.
    #[cfg(feature = "bench")]
    pub fn text_built(&self) -> bool {
        self.unread.borrow().is_none()
    }

    /// Both panes' views, the old one first.
    #[cfg(feature = "bench")]
    pub fn views(&self) -> &[sourceview5::View; 2] {
        &self.views
    }

    /// Show Changes, where the tab offers it.
    #[cfg(feature = "bench")]
    pub fn changes_toggle(&self) -> Option<&gtk::ToggleButton> {
        self.changes.get()
    }

    /// What takes the keyboard when the tab's pane does: the drawing's canvas or the notebook
    /// viewer while it is shown, the right column, what it compares to, or the text alone while
    /// it is shown.
    pub fn key_target(&self) -> gtk::Widget {
        if let Some(notebook) = self.notebook() {
            return notebook.key_target();
        }
        match self.drawing() {
            Some(drawing) => drawing.key_target(),
            None => self.view().clone().upcast(),
        }
    }

    /// What the find bar searches: nothing while the drawing is shown or the notebook viewer,
    /// which answers find itself (`App::notebook_of`), the text alone while it is, else the pane
    /// `focused` is, or the right one, as [`Self::key_target`].
    pub fn finder(&self, focused: Option<&sourceview5::View>) -> Option<Rc<Finder>> {
        if self.drawing().is_some() || self.notebook().is_some() {
            return None;
        }
        if let Some(alone) = self.shown_alone() {
            return Some(alone.finder.clone());
        }
        let at = self.views.iter().position(|view| Some(view) == focused);
        Some(self.finders[at.unwrap_or(1)].clone())
    }

    /// The pane the editing chords act on from the palette: the right one, as [`Self::key_target`].
    pub fn view(&self) -> &sourceview5::View {
        match self.shown_alone() {
            Some(alone) => &alone.view,
            None => &self.views[1],
        }
    }
}

impl Drop for DiffTab {
    /// Release the font provider, as a text tab does: a Git row's tab is built twice, once as it
    /// is put up and again once its texts are read.
    fn drop(&mut self) {
        if let (Some(display), Some(provider)) =
            (gtk::gdk::Display::default(), self.font.borrow_mut().take())
        {
            gtk::style_context_remove_provider_for_display(&display, &provider);
        }
    }
}

impl Alone {
    /// Put the caret on the line `right`, the right column, has it on, and say which line `right`
    /// has at the top of its view. Both hold the same text, line for line.
    fn follow(&self, right: &sourceview5::View) -> i32 {
        let shown = right.buffer();
        let caret = shown.iter_at_mark(&shown.get_insert()).line();
        if let Some(at) = self.buffer.iter_at_line(caret) {
            self.buffer.place_cursor(&at);
        }
        right.line_at_y(right.visible_rect().y()).0.line()
    }

    /// Scroll `line` to the top of the view, once GTK has measured the view: one just built
    /// would stop short of it ([`editor::when_measured`]).
    fn scroll_to(&self, line: i32) {
        let Some(at) = self.buffer.iter_at_line(line) else {
            return;
        };
        self.buffer.move_mark(&self.top, &at);
        let top = self.top.clone();
        editor::when_measured(&self.view, false, move |view| {
            view.scroll_to_mark(&top, 0.0, true, 0.0, 0.0)
        });
    }
}

/// Whether the comparison of `old` and `new` from `file` is drawn as well: a diagram's, named as
/// one or an `.xml` whose text says it is one.
pub(crate) fn draws(file: &str, old: &str, new: &str) -> bool {
    let holds = |text: &str| accent_core::path::holds_diagram(file, text);
    !(old.is_empty() && new.is_empty()) && (holds(new) || holds(old))
}

/// Show Drawing, as it opens: down, with the drawing shown.
fn drawing_toggle() -> gtk::ToggleButton {
    gtk::ToggleButton::builder()
        .icon_name("filetype-diagram-symbolic")
        .tooltip_text("Show Drawing")
        .active(true)
        .css_classes(["flat", "chrome-fade"])
        .focus_on_click(false)
        .build()
}

/// A toggle that is `of` in another title row: pressed and let go with it, and as sensitive and
/// as tooltipped as it is.
fn twin(of: &gtk::ToggleButton) -> gtk::ToggleButton {
    let twin = gtk::ToggleButton::builder()
        .icon_name(of.icon_name().unwrap_or_default())
        .css_classes(["flat", "chrome-fade"])
        .focus_on_click(false)
        .build();
    of.bind_property("active", &twin, "active")
        .bidirectional()
        .sync_create()
        .build();
    for property in ["sensitive", "tooltip-text"] {
        of.bind_property(property, &twin, property)
            .sync_create()
            .build();
    }
    twin
}

/// Show Changes, as it opens: down, with the comparison shown. A click leaves the keyboard where
/// it was.
fn changes_toggle() -> gtk::ToggleButton {
    gtk::ToggleButton::builder()
        .icon_name("view-dual-symbolic")
        .tooltip_text("Show Changes")
        .active(true)
        .css_classes(["flat", "chrome-fade"])
        .focus_on_click(false)
        .build()
}

//! One cell's widgets: its source, the `[n]` its run was counted as, its outputs under it, and the
//! strip below it where a cell can be added after it. The source is a plain label of the same
//! text until the cell nears the view and the tab builds its editor (`NotebookTab::editor`). The
//! buttons and the strip's own buttons are the notebook's, one of each, moved to the cell they
//! serve ([`Tools`], [`inserter`]): a long notebook would otherwise build them per cell up front.
//! The buttons stand in a rail right of every cell, so they cover none of it.

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

use accent_core::note::Syntax;
use accent_core::notebook::{Cell, CellId, Format, Kind, Output};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use sourceview5::prelude::{GutterRendererExt as _, ViewExt as _};

use super::output::Outputs;
use super::placeholder::{Margins, Placeholder};
use crate::debug::breakpoints::{self, Breakpoint, Gutter};
use crate::editor::Flavour;
use crate::preview::Preview;
use crate::widgets::Fade;

pub struct CellView {
    pub id: CellId,
    pub kind: Kind,
    /// The cell and the strip under it, the unit the notebook's column holds.
    pub root: gtk::Box,
    /// The cell and its rail, where the pointer brings the buttons.
    pub row: gtk::Box,
    /// The cell itself, outlined in the accent while selected and the keyboard is in it.
    pub card: gtk::Box,
    /// The room right of the cell where the buttons stand while they serve it ([`stand`]).
    pub rail: gtk::Box,
    /// The strip under the cell, where the add buttons show while the pointer is over it.
    pub gap: gtk::Overlay,
    /// `[n]`, the count of the run that left the outputs; `[*]` while a run waits or runs. Not
    /// in a markdown cell, whose heading markers hang where it would be.
    count: gtk::Label,
    /// How wide the `[n]` column is ([`count_width`]).
    gutter: std::cell::Cell<i32>,
    /// How wide a code cell's marks column is, which a markdown cell's text moves by too
    /// ([`marks_width`]); 0 in a notebook that cannot be debugged.
    marks: std::cell::Cell<i32>,
    /// Execution state shown beside Run Cell.
    pub execution: std::cell::Cell<Execution>,
    /// Last settled result while another request may still show Running.
    pub last_result: std::cell::Cell<Execution>,
    body: gtk::Box,
    /// The source laid out as the editor will lay it out, holding its place until it is built.
    placeholder: Placeholder,
    editor: OnceCell<Editor>,
    /// A markdown cell's page, rendered while the notebook is read (`NotebookTab::reading`), and
    /// shown in place of its source once a render has settled ([`reveal_rendered`]).
    ///
    /// [`reveal_rendered`]: Self::reveal_rendered
    rendered: RefCell<Option<Preview>>,
    /// The height a new editor is held at, its placeholder's, until its lines are laid out as
    /// far ([`refit`](Self::refit)); [`UNSIZED`] until the cell has a width to hold it for.
    hold: Rc<std::cell::Cell<i32>>,
    /// The editor's paste that links a URL over a selection, which Paste as Plain Text holds back.
    paste_link: OnceCell<gtk::glib::SignalHandlerId>,
    /// A markdown cell's spell checker, made the first time it is turned on.
    pub spell: RefCell<Option<libspelling::TextBufferAdapter>>,
    pub outputs: Outputs,
    /// What `input()` asks under the outputs, while it asks.
    asking: RefCell<Option<gtk::Box>>,
    /// The line under the outputs saying the kernel stopped sending output, until it ends.
    muted: RefCell<Option<gtk::Label>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Execution {
    Unrun,
    Running,
    Succeeded,
    Failed,
    StaleSucceeded,
    StaleFailed,
}

impl Execution {
    pub(super) fn stale(self) -> Execution {
        match self {
            Execution::Succeeded | Execution::StaleSucceeded => Execution::StaleSucceeded,
            Execution::Failed | Execution::StaleFailed => Execution::StaleFailed,
            Execution::Unrun | Execution::Running => Execution::Unrun,
        }
    }

    fn for_cell(cell: &Cell) -> Execution {
        if cell
            .outputs()
            .iter()
            .any(|o| matches!(o, Output::Error { .. }))
        {
            Execution::Failed
        } else if cell.count().is_some() {
            Execution::Succeeded
        } else {
            Execution::Unrun
        }
    }

    fn label(self) -> &'static str {
        match self {
            Execution::Unrun => "Not run",
            Execution::Running => "Running",
            Execution::Succeeded => "Succeeded",
            Execution::Failed => "Failed",
            Execution::StaleSucceeded => "Previous run succeeded. Output may be out of date",
            Execution::StaleFailed => "Previous run failed. Output may be out of date",
        }
    }

    fn class(self) -> &'static str {
        match self {
            Execution::Unrun => "unrun",
            Execution::Running => "running",
            Execution::Succeeded => "succeeded",
            Execution::Failed => "failed",
            Execution::StaleSucceeded => "stale-succeeded",
            Execution::StaleFailed => "stale-failed",
        }
    }
}

/// A cell's editor, built once the cell nears the view.
#[derive(Clone)]
pub struct Editor {
    pub view: sourceview5::View,
    pub buffer: sourceview5::Buffer,
    /// What the other occurrences of the selection are painted with.
    pub occurrence: gtk::TextTag,
    /// A code cell's breakpoints and paused line, in a notebook that can be debugged.
    pub marks: Option<Rc<Marks>>,
}

/// A code cell's breakpoints and the line its run is paused on, in its marks column, as a code
/// tab holds its own.
pub struct Marks {
    view: sourceview5::View,
    buffer: sourceview5::Buffer,
    breakpoints: RefCell<Vec<Breakpoint>>,
    pub execution: RefCell<Option<sourceview5::Mark>>,
    /// The cell's diagnostics laid again around the breakpoints, once it has them.
    pub remark: RefCell<Option<Box<dyn Fn()>>>,
    /// Whether a diagnostic's message ends a line of the cell, once it has them.
    pub messages: RefCell<Option<Messages>>,
}

/// Whether a diagnostic's message ends a line of a cell.
pub type Messages = Box<dyn Fn(i32) -> bool>;

impl Gutter for Marks {
    fn buffer(&self) -> &sourceview5::Buffer {
        &self.buffer
    }

    fn view(&self) -> &sourceview5::View {
        &self.view
    }

    fn breakpoints(&self) -> &RefCell<Vec<Breakpoint>> {
        &self.breakpoints
    }

    fn remarked(&self) {
        if let Some(remark) = self.remark.borrow().as_ref() {
            remark();
        }
    }

    fn has_message(&self, line: i32) -> bool {
        (self.messages.borrow().as_ref()).is_some_and(|messages| messages(line))
    }
}

impl Editor {
    pub fn text(&self) -> String {
        let (start, end) = self.buffer.bounds();
        self.buffer.text(&start, &end, true).to_string()
    }
}

impl CellView {
    /// `cell`'s widgets, its source shown by a placeholder until [`build_editor`](Self::build_editor),
    /// its `[n]` column `gutter` wide and a code cell's marks column `marks`, its outputs at the
    /// notebook's `zoom` and read after the definitions it `declared`.
    pub fn new(
        cell: &Cell,
        (gutter, marks): (i32, i32),
        zoom: &Rc<std::cell::Cell<f64>>,
        declared: &Rc<RefCell<String>>,
    ) -> CellView {
        let count = gtk::Label::builder()
            .label(count_label(cell))
            .width_request(gutter)
            .xalign(1.0)
            .valign(gtk::Align::Start)
            .margin_top(8)
            .build();
        count.add_css_class("notebook-count");

        let placeholder = Placeholder::new(
            cell.source(),
            cell.kind(),
            Margins {
                left: source_start(cell.kind(), gutter, marks),
                right: MARGIN,
                top: EDGE,
                bottom: EDGE,
            },
        );

        let outputs = Outputs::new(cell, zoom.clone(), declared.clone());
        let body = gtk::Box::new(gtk::Orientation::Vertical, 6);
        body.set_hexpand(true);
        body.append(&placeholder);
        body.append(&outputs.widget);

        let card = gtk::Box::new(gtk::Orientation::Horizontal, SPACING);
        card.add_css_class("notebook-cell");
        card.set_hexpand(true);
        if cell.kind() != Kind::Markdown {
            card.append(&count);
        }
        card.append(&body);
        // Every cell's, whether its buttons stand there or not, so nothing moves when they do.
        let rail = gtk::Box::new(gtk::Orientation::Vertical, 0);
        rail.set_width_request(RAIL);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, SPACING);
        row.append(&card);
        row.append(&rail);

        let room = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let gap = gtk::Overlay::builder().child(&room).build();
        gap.add_css_class("notebook-gap");
        gap.set_margin_end(RAIL_ROOM);
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&row);
        root.append(&gap);
        CellView {
            id: cell.id(),
            kind: cell.kind(),
            root,
            row,
            card,
            rail,
            gap,
            count,
            gutter: std::cell::Cell::new(gutter),
            marks: std::cell::Cell::new(marks),
            execution: std::cell::Cell::new(Execution::for_cell(cell)),
            last_result: std::cell::Cell::new(Execution::for_cell(cell)),
            body,
            placeholder,
            editor: OnceCell::new(),
            rendered: RefCell::default(),
            hold: Rc::default(),
            paste_link: OnceCell::new(),
            spell: RefCell::default(),
            outputs,
            asking: RefCell::default(),
            muted: RefCell::default(),
        }
    }

    /// The `[n]` column is `gutter` wide now: a code cell's count takes it, and a markdown cell's
    /// text starts past it, its markers measured again once the view's font is in.
    pub fn set_gutter(&self, gutter: i32) {
        if self.gutter.replace(gutter) == gutter {
            return;
        }
        self.count.set_width_request(gutter);
        self.set_margins();
    }

    /// A code cell's marks column is `marks` wide now, which a markdown cell's text moves by.
    pub fn set_marks(&self, marks: i32) {
        if self.marks.replace(marks) == marks {
            return;
        }
        if let Some(editor) = self.editor().filter(|e| e.marks.is_some()) {
            size_marks(&editor.view, marks);
        }
        self.set_margins();
    }

    /// Where the text starts, as the `[n]` and marks columns stand.
    fn set_margins(&self) {
        let (gutter, marks) = (self.gutter.get(), self.marks.get());
        let start = text_start(self.kind, gutter, marks);
        self.placeholder
            .set_left_margin(source_start(self.kind, gutter, marks));
        if let Some(editor) = self.editor() {
            editor.view.set_left_margin(start);
        }
        if let Some(page) = self.rendered.borrow().as_ref() {
            page.set_margins(start, MARGIN, EDGE, EDGE);
        }
    }

    /// Paste as Plain Text into the editor: the paste that would link a URL held back.
    pub fn paste_verbatim(&self) {
        if let (Some(editor), Some(link)) = (self.editor(), self.paste_link.get()) {
            crate::editor::paste_verbatim(&editor.view, link);
        }
    }

    pub fn set_count(&self, text: &str) {
        if self.count.label() != text {
            self.count.set_label(text);
        }
    }

    /// Ask for a line under the outputs, as `input()` does: `prompt` before an entry, its
    /// characters hidden for a `password`, and Return handing what was typed to `answer`, the
    /// entry then kept, greyed, until the run ends ([`end_ask`](Self::end_ask)). It fades in.
    pub fn ask(
        &self,
        prompt: &str,
        password: bool,
        answer: impl Fn(String) + 'static,
    ) -> gtk::Widget {
        self.end_ask();
        let entry: gtk::Widget = match password {
            true => {
                let entry = gtk::PasswordEntry::builder()
                    .show_peek_icon(true)
                    .hexpand(true)
                    .build();
                entry.connect_activate(move |entry| {
                    entry.set_sensitive(false);
                    answer(entry.text().to_string());
                });
                entry.upcast()
            }
            false => {
                let entry = gtk::Entry::builder().hexpand(true).build();
                entry.connect_activate(move |entry| {
                    entry.set_sensitive(false);
                    answer(entry.text().to_string());
                });
                entry.upcast()
            }
        };
        let label = gtk::Label::new(Some(prompt));
        label.add_css_class("notebook-output");
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row.append(&label);
        row.append(&entry);
        self.body.append(&row);
        crate::widgets::fade_in(&row);
        self.asking.replace(Some(row));
        entry
    }

    /// `input()` is answered, or its run over: the entry goes.
    pub fn end_ask(&self) {
        if let Some(row) = self.asking.take() {
            self.body.remove(&row);
        }
    }

    /// Say under the outputs that the kernel stopped sending output, as the line over a long
    /// output says what it hides, offering Restart Kernel, which `restart` does. It fades in.
    pub fn say_muted(&self, restart: impl Fn() + 'static) {
        if self.muted.borrow().is_some() {
            return;
        }
        let label = gtk::Label::builder()
            .label(MUTED)
            .use_markup(true)
            .wrap(true)
            .xalign(0.0)
            .build();
        label.add_css_class("monospace");
        label.connect_activate_link(move |_, _| {
            restart();
            glib::Propagation::Stop
        });
        self.body.append(&label);
        crate::widgets::fade_in(&label);
        self.muted.replace(Some(label));
    }

    /// The kernel that stopped sending output ended: the line saying so goes.
    pub fn end_muted(&self) {
        if let Some(label) = self.muted.take() {
            self.body.remove(&label);
        }
    }

    /// The line saying the kernel stopped sending output, while it shows.
    #[cfg(feature = "bench")]
    pub fn muted(&self) -> Option<gtk::Label> {
        self.muted.borrow().clone()
    }

    #[cfg(feature = "bench")]
    pub fn count_text(&self) -> String {
        self.count.label().to_string()
    }

    /// What `input()` asks: its prompt, whether the entry hides what is typed, and the entry.
    #[cfg(feature = "bench")]
    pub fn asking(&self) -> Option<(String, bool, gtk::Widget)> {
        let row = self.asking.borrow().clone()?;
        let prompt = row.first_child().and_downcast::<gtk::Label>()?;
        let entry = prompt.next_sibling()?;
        let password = entry.is::<gtk::PasswordEntry>();
        Some((prompt.label().to_string(), password, entry))
    }

    /// The editor, once built.
    pub fn editor(&self) -> Option<&Editor> {
        self.editor.get()
    }

    /// What holds the source, and whether it is the editor rather than the placeholder.
    #[cfg(feature = "bench")]
    pub fn source_widget(&self) -> (bool, gtk::Widget) {
        match self.editor() {
            Some(editor) => (true, editor.view.clone().upcast()),
            None => (false, self.placeholder.clone().upcast()),
        }
    }

    /// Build the editor over `source` in the placeholder's place, a code cell coloured as
    /// `language`, read only while `presenting`, and its marks column shown where it has one.
    pub fn build_editor(
        &self,
        source: &str,
        language: Option<&sourceview5::Language>,
        presenting: bool,
    ) -> Editor {
        let flavour = flavour(self.kind);
        let language = match self.kind {
            Kind::Code => language.cloned(),
            _ => None,
        };
        let (view, buffer) = crate::editor::build(flavour, language, source);
        // The notebook's one history records what is typed (`history.rs`).
        buffer.set_enable_undo(false);
        view.set_left_margin(text_start(self.kind, self.gutter.get(), self.marks.get()));
        view.set_right_margin(MARGIN);
        view.set_top_margin(EDGE);
        view.set_bottom_margin(EDGE);
        view.set_hexpand(true);
        view.set_editable(!presenting);
        // Before any find tag, which paints over it.
        let occurrence = crate::editor::occurrence_tag(&buffer);
        let _ = self.paste_link.set(crate::editor::interact(&view, flavour));
        if flavour.is_note() {
            crate::editor::style_note(&view, &buffer, Syntax::Markdown, false);
            // The tags' colours, and the markers' widths, are read off the view's own font and
            // colour, which it has once it is realised: in the column, under the notebook's font
            // rule, which GTK has yet to hand its Pango context (`editor::refont`). Measured in the
            // font it was built in, a heading's marks hung short of their width at a zoom.
            view.connect_realize(|view| {
                crate::editor::refont(view);
                if let Some(buffer) = view.buffer().downcast_ref::<sourceview5::Buffer>() {
                    crate::editor::restyle_note(view, buffer, Syntax::Markdown);
                }
                crate::wrap::measure(view);
            });
        } else {
            view.add_css_class("notebook-source");
        }
        // A text view lays out only the lines its allocation reaches as it is allocated, the rest
        // in an idle after the frame is drawn, which asks for its height a frame or more late
        // (ISSUES.md). Held at its placeholder's height, as tall as its text will be, it lays them
        // all out in its first allocation, so the cell keeps its height as the editor takes its
        // place. A placeholder taller than the text lets go of it a moment later. An editor built
        // before its cell was ever laid out, as giving the cell the keyboard while the notebook
        // opens builds it, is held once the cell has a width ([`refit`](Self::refit)), where it
        // grew a line a layout (2026-11-25); its placeholder stays out of sight until then, in
        // the notebook's font.
        let held = self.placeholder.height();
        self.body.prepend(&view);
        if held > 0 {
            self.hold_at(&view, held);
            self.body.remove(&self.placeholder);
        } else {
            self.placeholder.set_visible(false);
            self.hold.set(UNSIZED);
        }
        // Read rendered, the cell keeps its editor out of sight for the caret's place.
        view.set_visible(!self.shows_rendered());
        let marks = (self.kind == Kind::Code && self.marks.get() > 0).then(|| {
            view.set_show_line_marks(true);
            size_marks(&view, self.marks.get());
            let marks = Rc::new(Marks {
                view: view.clone(),
                buffer: buffer.clone(),
                breakpoints: RefCell::default(),
                execution: RefCell::default(),
                remark: RefCell::default(),
                messages: RefCell::default(),
            });
            breakpoints::install(&marks);
            view.connect_realize(breakpoints::restyle);
            marks
        });
        let editor = Editor {
            view,
            buffer,
            occurrence,
            marks,
        };
        let _ = self.editor.set(editor.clone());
        editor
    }

    /// The cell's text views: its editor, once built, its rendered page, and its outputs drawn
    /// as text.
    pub fn text_views(&self) -> Vec<gtk::TextView> {
        let mut views = self.outputs.text_views();
        if let Some(page) = self.rendered.borrow().as_ref() {
            views.insert(0, page.text_view());
        }
        if let Some(editor) = self.editor() {
            views.insert(0, editor.view.clone().upcast());
        }
        views
    }

    /// Render `source` on `page` in this markdown cell, out of sight until the render has settled
    /// and [`reveal_rendered`](Self::reveal_rendered) shows it in place of the source; `rel` is
    /// the notebook, which the page's links are read from, and `declared` the definitions its
    /// formulas are read after.
    pub fn set_rendered(&self, page: Preview, rel: &str, source: &str, declared: &str) {
        let start = text_start(self.kind, self.gutter.get(), self.marks.get());
        page.set_margins(start, MARGIN, EDGE, EDGE);
        let widget = page.widget().clone();
        widget.set_visible(false);
        widget.set_focusable(false);
        widget.set_hexpand(true);
        self.body.prepend(&widget);
        page.render_after(rel, source, declared);
        self.rendered.replace(Some(page));
    }

    /// Whether the cell has a rendered page, shown or still rendering.
    pub fn has_rendered(&self) -> bool {
        self.rendered.borrow().is_some()
    }

    /// The rendered page in place of the source, once its render has settled.
    pub fn reveal_rendered(&self) {
        let rendered = self.rendered.borrow();
        let Some(page) = rendered.as_ref().filter(|p| p.settled()) else {
            return;
        };
        page.widget().set_visible(true);
        self.placeholder.set_visible(false);
        if let Some(editor) = self.editor() {
            editor.view.set_visible(false);
        }
    }

    /// Whether the rendered page shows in place of the source.
    pub fn shows_rendered(&self) -> bool {
        (self.rendered.borrow().as_ref()).is_some_and(|p| p.widget().is_visible())
    }

    /// The source again in place of the rendered page, which goes.
    pub fn drop_rendered(&self) {
        if let Some(page) = self.rendered.take() {
            self.body.remove(page.widget());
        }
        // Kept out of sight beside an editor still to be held ([`UNSIZED`]).
        self.placeholder.set_visible(self.editor().is_none());
        if let Some(editor) = self.editor() {
            editor.view.set_visible(true);
        }
    }

    /// Render `source` again on the page, if there is one, after `declared`; the same text after
    /// the same operators again changes nothing.
    pub fn render_source(&self, rel: &str, source: &str, declared: &str) {
        if let Some(page) = self.rendered.borrow().as_ref() {
            page.render_after(rel, source, declared);
        }
    }

    /// Run `f` on the rendered page, if there is one.
    pub fn with_rendered<T>(&self, f: impl FnOnce(&Preview) -> T) -> Option<T> {
        self.rendered.borrow().as_ref().map(f)
    }

    /// Where source line `line` (1-based) shows on the rendered page, while it shows.
    pub fn rendered_line(&self, line: u32) -> Option<(gtk::TextView, gtk::TextIter)> {
        let rendered = self.rendered.borrow();
        let page = rendered.as_ref().filter(|p| p.widget().is_visible())?;
        Some((page.text_view(), page.iter_of_line(line)))
    }

    /// Ask again for the height of each text view whose request no longer matches what it was
    /// given: a text view re-wraps to a new width inside its own allocation, and GTK drops the
    /// resize it asks for there (ISSUES.md), so it would keep its old height until the next scroll.
    /// A new editor held at its placeholder's height asks for its own once its lines are laid
    /// out that far, and one built before its cell had a width is held once it has one.
    pub fn refit(&self) {
        if let Some(editor) = self.editor()
            && self.hold.get() == UNSIZED
            && editor.view.width() > 0
        {
            let held = self.placeholder.height_at(editor.view.width());
            self.body.remove(&self.placeholder);
            self.hold_at(&editor.view, held);
        }
        let held = self.hold.get();
        if let Some(editor) = self
            .editor()
            .filter(|e| held > 0 && laid_out_height(&e.view) >= held)
        {
            self.hold.set(0);
            editor.view.set_size_request(-1, -1);
        }
        for view in self.text_views() {
            let width = view.width();
            if width > 0 && view.measure(gtk::Orientation::Vertical, width).1 != view.height() {
                view.queue_resize();
            }
        }
    }

    /// Hold the new editor `view` at `held`, its text's height, until [`refit`](Self::refit)
    /// lets go or [`HOLD_AT_MOST`] has passed.
    fn hold_at(&self, view: &sourceview5::View, held: i32) {
        view.set_size_request(-1, held);
        self.hold.set(held);
        let (hold, weak) = (self.hold.clone(), view.downgrade());
        glib::timeout_add_local_once(HOLD_AT_MOST, move || {
            if let Some(view) = weak.upgrade().filter(|_| hold.replace(0) > 0) {
                view.set_size_request(-1, -1);
            }
        });
    }

    /// The editor's text, once it is built; until then the model's is the cell's.
    pub fn text(&self) -> Option<String> {
        self.editor().map(Editor::text)
    }

    pub fn shows_source(&self, source: &str) -> bool {
        self.editor().map_or_else(
            || self.placeholder.text() == source,
            |editor| editor.text() == source,
        )
    }

    /// How many lines its text is, as a buffer counts them: what focus mode's fade counts in.
    pub fn line_count(&self) -> i32 {
        match self.editor() {
            Some(editor) => editor.buffer.line_count(),
            None => self.placeholder.text().split('\n').count() as i32,
        }
    }

    /// The model's text for a cell with no editor yet.
    pub fn set_source(&self, source: &str) {
        if self.editor().is_none() && self.placeholder.text() != source {
            self.placeholder.set_text(source);
        }
    }

    pub fn set_selected(&self, on: bool) {
        match on {
            true => self.card.add_css_class("selected"),
            false => self.card.remove_css_class("selected"),
        }
    }

    /// Read only: a presented notebook.
    pub fn set_presenting(&self, on: bool) {
        if let Some(editor) = self.editor() {
            editor.view.set_editable(!on);
        }
    }
}

/// How tall `view`'s lines are as it has laid them out so far, with its margins: its own height
/// request, which a size request over it hides. Lines not laid out yet count as tall as they were
/// last laid out, or not at all.
fn laid_out_height(view: &sourceview5::View) -> i32 {
    let (y, height) = view.line_yrange(&view.buffer().end_iter());
    y + height + view.top_margin() + view.bottom_margin()
}

/// A code cell's `[n]`, `[ ]` for one never run; nothing for another kind.
pub fn count_label(cell: &Cell) -> String {
    match (cell.kind(), cell.count()) {
        (Kind::Code, Some(n)) => format!("[{n}]"),
        (Kind::Code, None) => "[ ]".to_string(),
        _ => String::new(),
    }
}

/// The room between a cell's `[n]` column and its text, and between the cell and its rail.
const SPACING: i32 = 6;
/// How wide a cell's rail is: a button's width (`.notebook-tools button`).
const RAIL: i32 = 34;
/// The room the rail takes right of a cell, which the add strips leave too, to be centred under
/// the cell.
pub const RAIL_ROOM: i32 = RAIL + SPACING;
/// The margins of a cell's text inside its editor.
const MARGIN: i32 = 8;
/// The room above and below a cell's text inside its editor.
const EDGE: i32 = 6;
/// What a cell says once the kernel stopped sending output (`say_muted`).
const MUTED: &str = "<span fgalpha=\"55%\">The kernel stopped sending output.</span>  \
                     <a href=\"restart\">Restart Kernel</a>";
/// What [`CellView::hold`] is while an editor waits for its cell's width to be held at.
const UNSIZED: i32 = -1;
/// How long a new editor is held at its placeholder's height at most, for a placeholder taller
/// than its text: long enough for a busy machine to have laid out the rest, which `refit` lets
/// go of at once.
const HOLD_AT_MOST: std::time::Duration = std::time::Duration::from_secs(1);

/// How wide the `[n]` column is: six characters of `widget`'s font set in monospace, as the
/// count is, so `[9999]` fits.
pub fn count_width(widget: &impl IsA<gtk::Widget>) -> i32 {
    let layout = widget.create_pango_layout(Some("[0000]"));
    let mut font = layout.context().font_description().unwrap_or_default();
    font.set_family("monospace");
    layout.set_font_description(Some(&font));
    layout.pixel_size().0
}

/// Where a cell's text starts in its editor. A markdown cell has no `[n]` column: its text starts
/// where a code cell's does, past the code cells' marks column too, and its heading markers hang
/// in the column's room, as a note's hang in its page margin.
fn text_start(kind: Kind, gutter: i32, marks: i32) -> i32 {
    match kind {
        Kind::Markdown => gutter + SPACING + marks + MARGIN,
        Kind::Code | Kind::Raw => MARGIN,
    }
}

/// Where a cell's text starts before its editor is built: a code cell's past the marks column its
/// editor will have.
fn source_start(kind: Kind, gutter: i32, marks: i32) -> i32 {
    match kind {
        Kind::Code => marks + MARGIN,
        _ => text_start(kind, gutter, marks),
    }
}

/// How wide a code cell's marks column is in the code font at `zoom`: GtkSourceView's renderer
/// for them takes its view's line height less 2 px (`measure_line_height`), measured once as it
/// is added, which [`size_marks`] keeps to the font as it changes.
pub fn marks_width(widget: &impl IsA<gtk::Widget>, zoom: f64) -> i32 {
    let mut font = gtk::pango::FontDescription::from_string(&crate::platform::monospace_font());
    font.set_size((f64::from(font.size()) * zoom).round() as i32);
    let layout = widget.create_pango_layout(Some("QWERTY"));
    layout.set_font_description(Some(&font));
    layout.pixel_size().1 - 2
}

/// Hold `view`'s marks column at `width`, its icons by each line's first row as a code tab's are.
fn size_marks(view: &sourceview5::View, width: i32) {
    let gutter = sourceview5::prelude::ViewExt::gutter(view, gtk::TextWindowType::Left);
    let mut child = gutter.first_child();
    while let Some(widget) = child {
        if let Some(icons) = widget.downcast_ref::<sourceview5::GutterRendererPixbuf>() {
            icons.set_alignment_mode(sourceview5::GutterRendererAlignmentMode::First);
            icons.set_size_request(width, -1);
        }
        child = widget.next_sibling();
    }
}

pub fn flavour(kind: Kind) -> Flavour {
    match kind {
        Kind::Markdown => Flavour::Note(Syntax::Markdown),
        Kind::Code | Kind::Raw => Flavour::Code,
    }
}

/// Where a code cell stands with its notebook's kernel, which its run button follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    /// Neither waiting nor running: Run Cell.
    Free,
    /// Waiting for the kernel to start or behind another run: Run Cell, greyed.
    Waiting,
    /// The run the kernel is on: Stop in Run Cell's place, which interrupts it.
    Running,
}

/// The cell buttons, one column of them the notebook stands in the rail of the cell it serves:
/// Run Cell beside a code cell of a notebook that runs, or Stop while the kernel runs that cell,
/// Move Cell Up, Move Cell Down, Delete Cell and a More menu with the rest.
pub struct Tools {
    pub bar: gtk::Box,
    pub run: gtk::Button,
    pub stop: gtk::Button,
    status: gtk::Box,
    /// Whether the notebook's code cells run: an `.ipynb`'s, not marimo's.
    runs: bool,
    /// Whether the cell it serves is a code cell that runs, which has Run Cell or Stop.
    runnable: std::cell::Cell<bool>,
    pub up: gtk::Button,
    pub down: gtk::Button,
    pub delete: gtk::Button,
    pub more: gtk::MenuButton,
    /// The cell it serves.
    pub cell: std::cell::Cell<Option<CellId>>,
    /// That cell's rail, where the notebook's overlay stands the bar ([`stand`]); the one it
    /// stood in while it fades out.
    pub rail: Rc<RefCell<Option<gtk::Widget>>>,
    /// The bar's fade in at each cell it comes to, and out where it was when it goes.
    fade: Fade,
    /// Run Cell's and Stop's, each fading in as it takes the other's place.
    run_fade: Fade,
    stop_fade: Fade,
}

impl Tools {
    pub fn new(format: Format) -> Tools {
        // None takes the keyboard from the cell it acts on, whose outline goes with it.
        let button = |icon: &str, action: &str| {
            let b = gtk::Button::builder()
                .icon_name(icon)
                .tooltip_text(crate::actions::label_of(action))
                .focus_on_click(false)
                .build();
            b.add_css_class("flat");
            b
        };
        let run = button("media-playback-start-symbolic", "win.notebook-run-cell");
        let stop = button("media-playback-stop-symbolic", "win.notebook-interrupt");
        let status = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        status.add_css_class("notebook-execution");
        status.set_halign(gtk::Align::Center);
        let up = button("go-up-symbolic", "win.notebook-move-up");
        let down = button("go-down-symbolic", "win.notebook-move-down");
        let delete = button("user-trash-symbolic", "win.notebook-delete-cell");
        let more = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .tooltip_text("More")
            .menu_model(&cell_menu())
            .focus_on_click(false)
            .build();
        more.add_css_class("flat");
        // A column beside the cell's top, so a cell covers nothing and is as tall as its text
        // and its outputs (user decision 2026-10-24).
        let bar = gtk::Box::new(gtk::Orientation::Vertical, 0);
        bar.add_css_class("notebook-tools");
        // It goes with the chrome while the user types (`App::hide_chrome`).
        bar.add_css_class("chrome-fade");
        bar.set_visible(false);
        bar.append(&status);
        for b in [&run, &stop, &up, &down, &delete] {
            bar.append(b);
        }
        bar.append(&more);
        let (fade, run_fade, stop_fade) = (Fade::new(&bar), Fade::new(&run), Fade::new(&stop));
        Tools {
            bar,
            run,
            stop,
            status,
            runs: format == Format::Ipynb,
            runnable: std::cell::Cell::new(false),
            up,
            down,
            delete,
            more,
            cell: std::cell::Cell::new(None),
            rail: Rc::default(),
            fade,
            run_fade,
            stop_fade,
        }
    }

    /// Stand in `view`'s rail, or nowhere, its cell where it stands with the kernel (`turn`).
    /// The bar fades in at a cell it comes to and out where it stood when it goes, as it was and
    /// taking no clicks (DESIGN.md, Motion); out of a cell no longer there, it goes at once.
    pub fn place(&self, view: Option<&CellView>, turn: Turn) {
        if let Some(view) = view {
            let code = view.kind == Kind::Code;
            self.runnable.set(self.runs && code);
            // A new cell's face comes with the bar, not on its own.
            self.set_turn(turn, self.cell.get() == Some(view.id));
            self.status.set_visible(self.runs && code);
            self.show_execution(view.execution.get());
        }
        let id = view.map(|v| v.id);
        if self.cell.replace(id) != id {
            let rail = self.rail.borrow().clone();
            match view {
                // Back to the cell it is leaving, turned round where it is.
                Some(view) if rail.as_ref() == Some(view.rail.upcast_ref::<gtk::Widget>()) => {
                    self.fade.to(1.0)
                }
                Some(view) => {
                    self.rail.replace(Some(view.rail.clone().upcast()));
                    self.fade.fade_in();
                }
                None if rail.as_ref().is_some_and(|rail| rail.root().is_some()) => {
                    self.fade.to(0.0)
                }
                None => self.bar.set_visible(false),
            }
            self.bar.set_can_target(view.is_some());
        }
        if let Some(overlay) = self.bar.parent() {
            overlay.queue_allocate();
        }
    }

    /// Run Cell, greyed while the cell waits, or Stop in its place while the kernel runs it,
    /// fading in as it takes the other's place.
    pub fn show_turn(&self, turn: Turn) {
        self.set_turn(turn, true);
    }

    fn set_turn(&self, turn: Turn, fade: bool) {
        let runnable = self.runnable.get();
        let (run, stop) = (
            runnable && turn != Turn::Running,
            runnable && turn == Turn::Running,
        );
        let swapped = fade && (self.run.is_visible() && stop || self.stop.is_visible() && run);
        self.run.set_visible(run);
        self.stop.set_visible(stop);
        if swapped {
            match stop {
                true => self.stop_fade.fade_in(),
                false => self.run_fade.fade_in(),
            }
        }
        self.run.set_sensitive(turn != Turn::Waiting);
    }

    pub fn show_execution(&self, state: Execution) {
        for class in [
            "unrun",
            "running",
            "succeeded",
            "failed",
            "stale-succeeded",
            "stale-failed",
        ] {
            self.status.remove_css_class(class);
        }
        self.status.add_css_class(state.class());
        self.status.set_tooltip_text(Some(state.label()));
        self.run
            .update_property(&[gtk::accessible::Property::Description(state.label())]);
    }
}

/// Where the notebook's overlay stands `bar`: in `rail`, at its cell's top, unless the notebook
/// ends too soon below for the whole bar, which then ends where the notebook does.
pub fn stand(
    overlay: &gtk::Overlay,
    bar: &gtk::Widget,
    rail: Option<&gtk::Widget>,
) -> Option<gdk::Rectangle> {
    let at = rail?.compute_bounds(overlay)?;
    let tall = bar.preferred_size().1.height();
    let top = (at.y() as i32).min(overlay.height() - tall).max(0);
    Some(gdk::Rectangle::new(at.x() as i32, top, RAIL, tall))
}

/// The strip that adds a code or a markdown cell where it is, shown while the pointer is over it:
/// buttons of a button's size, as the sidebar's are.
pub fn inserter() -> (gtk::Box, gtk::Button, gtk::Button) {
    let add = |label: &str| {
        let b = gtk::Button::builder().label(label).build();
        b.add_css_class("flat");
        b
    };
    let (code, markdown) = (add("+ Code"), add("+ Markdown"));
    let strip = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    strip.set_halign(gtk::Align::Center);
    strip.add_css_class("notebook-inserter");
    strip.append(&code);
    strip.append(&markdown);
    (strip, code, markdown)
}

/// The cell's More menu: what the palette also does to the selected cell.
fn cell_menu() -> gio::Menu {
    let menu = gio::Menu::new();
    let section = |actions: &[&str]| {
        let s = gio::Menu::new();
        for action in actions {
            s.append(Some(crate::actions::label_of(action)), Some(action));
        }
        menu.append_section(None, &s);
    };
    section(&[
        "win.notebook-run-cell",
        "win.notebook-debug-cell",
        "win.notebook-clear-outputs",
    ]);
    section(&["win.notebook-insert-above", "win.notebook-insert-below"]);
    section(&[
        "win.notebook-to-code",
        "win.notebook-to-markdown",
        "win.notebook-to-raw",
    ]);
    section(&["win.notebook-split", "win.notebook-join"]);
    menu
}

/// The stylesheet every notebook shares, installed with the first one. The cell buttons are a
/// sidebar button's 34 px square, as wide as a cell's rail. A cell's strip is as tall
/// as the add buttons, Adwaita's 24 px and 5 px of padding above and below, which are put over it
/// while the pointer is there: shown at once, since a widget put under a resting pointer is not
/// hovered until the pointer moves. The strip over the first cell fades in and out on a hover
/// (DESIGN.md, Motion), the gaps' one as it is moved into each gap (`NotebookTab::place`), and
/// outputs going stale dim over the same time.
pub fn install_css() {
    thread_local! {
        static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    if DONE.with(|d| d.replace(true)) {
        return;
    }
    let Some(display) = gtk::gdk::Display::default() else {
        return;
    };
    let provider = gtk::CssProvider::new();
    let rules = "\
         .notebook-cell { border: 1px solid transparent; border-radius: 9px; padding: 4px; } \
         .notebook-cell.selected:focus-within { border-color: var(--accent-bg-color); } \
         .notebook-tools button { min-height: 24px; min-width: 24px; padding: 5px; } \
         .notebook-execution { min-width: 8px; min-height: 8px; margin: 6px 0; \
           border: 1px solid transparent; border-radius: 50%; } \
         .notebook-execution.unrun { background-color: \
           color-mix(in srgb, var(--window-fg-color) 30%, transparent); } \
         .notebook-execution.running { background-color: var(--warning-color); } \
         .notebook-execution.succeeded { background-color: var(--success-color); } \
         .notebook-execution.failed { background-color: var(--error-color); } \
         .notebook-execution.stale-succeeded { border: 1px solid var(--success-color); } \
         .notebook-execution.stale-failed { border: 1px solid var(--error-color); } \
         .notebook-inserter { opacity: 0; } \
         .notebook-gap { min-height: 34px; } \
         .notebook-inserter:not(.chrome-hidden):hover, \
         .notebook-inserter:not(.chrome-hidden):focus-within, \
         .notebook-gap .notebook-inserter:not(.chrome-hidden) { opacity: 1; } \
         .notebook-count { opacity: var(--dim-opacity); font-family: monospace; } \
         .notebook-outputs.stale { opacity: var(--dim-opacity); } \
         textview.notebook-source { border-radius: 6px; \
           box-shadow: inset 0 0 0 1px \
             color-mix(in srgb, currentColor var(--border-opacity), transparent); } \
         textview.notebook-output, textview.notebook-output > text { background: none; } \
         textview.notebook-stderr > text { background-color: \
           color-mix(in srgb, var(--error-color) 8%, transparent); }";
    provider.load_from_string(&format!(
        "{rules} .notebook-inserter, .notebook-outputs {{ transition: opacity {ms}ms {easing}; }}",
        ms = crate::widgets::FADE_MS,
        easing = crate::widgets::CSS_EASING,
    ));
    gtk::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use accent_core::notebook::{EMPTY_IPYNB, Edit, Run, read};

    #[test]
    fn stored_code_cells_show_their_last_known_result() {
        let mut notebook = read("empty.ipynb", EMPTY_IPYNB).unwrap();
        let id = notebook.cells()[0].id();
        assert_eq!(Execution::for_cell(&notebook.cells()[0]), Execution::Unrun);
        notebook.apply(Edit::Outputs {
            id,
            run: Some(Run::new(Some(1), Vec::new())),
        });
        assert_eq!(
            Execution::for_cell(&notebook.cells()[0]),
            Execution::Succeeded
        );
        let error = serde_json::json!({
            "output_type": "error", "ename": "ValueError", "evalue": "bad", "traceback": []
        });
        notebook.apply(Edit::Outputs {
            id,
            run: Some(Run::new(Some(2), vec![error])),
        });
        assert_eq!(Execution::for_cell(&notebook.cells()[0]), Execution::Failed);
    }
}

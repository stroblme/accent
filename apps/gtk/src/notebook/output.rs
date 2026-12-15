//! A cell's stored outputs as widgets, each in the first form core's `pick` says a widget draws
//! (user decision 2026-10-19): a picture, recoloured as an image is; a plain table as a grid;
//! markdown as a note's text; LaTeX typeset as a diagram's formula is (`crate::math`), its source
//! where it does not parse; JSON and text in monospace, ANSI colours from the terminal's palette.
//! What only a script draws says what it was.
//! A cell's outputs are built as its editor is, once it nears the view: until then a placeholder
//! as tall as they will be holds their place ([`Held`]). Pictures and formulas are drawn at the
//! notebook's zoom, as its text is set ([`Figure`]).
//! A run's new output fades in ([`Outputs::show`]); a right-click on an output offers Copy Output
//! for it alone ([`copied`]). While the notebook is read, a markdown output is rendered as a note's
//! preview renders it ([`Outputs::set_render`]). Their formulas are read after the operators the
//! notebook's markdown cells declare ([`Outputs::redeclare`]). A text output past [`NEWEST`]
//! shows its newest lines until Show All ([`Outputs::hide_head`]).

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::collections::HashSet;
use std::rc::Rc;

use accent_core::markdown;
use accent_core::note::Syntax;
use accent_core::notebook::bound;
use accent_core::notebook::output::{self as core, Form, Item, Output, Table};
use accent_core::notebook::{Cell as NotebookCell, Kind};
use adw::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, gio, glib, pango};
use unicode_width::UnicodeWidthStr;

use crate::editor::Flavour;
use crate::math;
use crate::preview::Preview;
use crate::{highlight, look, theme, widgets, wrap};

/// What the drill counts of a notebook's outputs.
#[cfg(feature = "bench")]
#[derive(Default, Clone, Copy)]
pub struct Counts {
    pub pictures: usize,
    pub recoloured: usize,
    pub tables: usize,
    pub latex: usize,
    pub typeset: usize,
    pub ansi: usize,
    pub placeholders: usize,
}

/// The parts of the outputs: what a theme change has to touch, and what the drill counts.
enum Part {
    /// A picture's data, decoded and recoloured on a worker each time the look changes.
    Picture {
        picture: Figure,
        bytes: Rc<Vec<u8>>,
        svg: bool,
        recoloured: Rc<Cell<bool>>,
    },
    Ansi(gtk::TextView),
    /// Markdown as a note's styled text, and its rendered page while the notebook is read.
    Markdown(sourceview5::View, sourceview5::Buffer, Option<Preview>),
    /// LaTeX, and its MathML as last read, `None` where it does not parse.
    Latex(String, Option<String>),
    Table,
    Placeholder,
}

/// A cell's outputs: the box they are drawn in, and a slot per output, so a run redraws only
/// the outputs it changed.
pub struct Outputs {
    pub widget: gtk::Box,
    /// Shared with Copy Output's action and the right-click, which find the output there.
    slots: Rc<RefCell<Vec<Slot>>>,
    /// What holds their place until they are built.
    held: RefCell<Option<Held>>,
    /// The notebook's zoom.
    zoom: Rc<Cell<f64>>,
    /// Whether what is shown was cleared since it was drawn ([`mark_cleared`](Self::mark_cleared)).
    cleared: Cell<bool>,
    /// What renders a markdown output's text on a page of its own while the notebook is read.
    render: RefCell<Option<Render>>,
    /// The definitions the notebook makes, which the formulas are read after.
    declared: Rc<RefCell<String>>,
    /// The text outputs, by their place, shown whole since Show All, until the outputs are
    /// cleared.
    whole: Rc<RefCell<HashSet<usize>>>,
    /// How many outputs have faded in.
    #[cfg(feature = "bench")]
    faded: Cell<usize>,
}

/// One output's widgets in the box, and its parts.
#[derive(Default)]
struct Slot {
    widgets: Vec<gtk::Widget>,
    parts: Vec<Part>,
    stream: Option<Stream>,
    /// What Copy Output takes of it; `None` offers no Copy Output.
    copy: Option<Copied>,
}

/// What Copy Output puts on the clipboard for one output.
#[derive(Debug, PartialEq)]
enum Copied {
    /// The text it shows, without its colours.
    Text(String),
    /// Its picture, as an image: its slot's [`Part::Picture`].
    Picture,
}

struct Stream {
    raw: String,
    stderr: bool,
    view: gtk::TextView,
}

impl Outputs {
    /// The place of `cell`'s outputs, a code cell's, or of the pictures a markdown cell carries,
    /// held until they are [built](Self::build), at the notebook's `zoom`, their formulas read
    /// after the definitions it has `declared`.
    pub fn new(cell: &NotebookCell, zoom: Rc<Cell<f64>>, declared: Rc<RefCell<String>>) -> Outputs {
        let shapes: Vec<Shape> = match cell.kind() {
            Kind::Code => cell.outputs().iter().map(shape).collect(),
            _ => pictures(cell.attachments()).map(picture_shape).collect(),
        };
        let widget = gtk::Box::new(gtk::Orientation::Vertical, SPACING);
        widget.add_css_class("notebook-outputs");
        let held = (!shapes.is_empty()).then(|| Held::new(shapes, zoom.clone()));
        if let Some(held) = &held {
            widget.append(held);
        }
        let slots = Rc::default();
        widget.insert_action_group("output", Some(&copy_action(&widget, &slots)));
        widget.add_controller(menu_click(&slots));
        Outputs {
            widget,
            slots,
            held: RefCell::new(held),
            zoom,
            cleared: Cell::new(false),
            render: RefCell::default(),
            declared,
            whole: Rc::default(),
            #[cfg(feature = "bench")]
            faded: Cell::new(0),
        }
    }

    /// Render the markdown outputs through `render` while the notebook is read, each page in
    /// place of its styled text once its render has settled; `None` takes the pages away again.
    pub fn set_render(&self, render: Option<Render>) {
        self.render.replace(render);
        for slot in self.slots.borrow_mut().iter_mut() {
            let mut added = Vec::new();
            for part in &mut slot.parts {
                let Part::Markdown(view, buffer, page) = part else {
                    continue;
                };
                if let Some(old) = page.take() {
                    self.widget.remove(old.widget());
                    slot.widgets.retain(|w| w != old.widget());
                    view.set_visible(true);
                }
                let (start, end) = buffer.bounds();
                *page = self.render_page(view, &buffer.text(&start, &end, false));
                added.extend(page.as_ref().map(|p| p.widget().clone()));
            }
            slot.widgets.extend(added);
        }
    }

    /// `text` on a page after `view`, out of sight until its render has settled and it takes the
    /// view's place; `None` while the notebook is not read.
    fn render_page(&self, view: &sourceview5::View, text: &str) -> Option<Preview> {
        let render = self.render.borrow().clone()?;
        let page = render(text)?;
        let widget = page.widget();
        widget.set_visible(false);
        widget.set_focusable(false);
        widget.set_hexpand(true);
        self.widget.insert_child_after(widget, Some(view));
        let (shown, source) = (widget.downgrade(), view.downgrade());
        page.connect_settled(move || {
            if let (Some(shown), Some(source)) = (shown.upgrade(), source.upgrade()) {
                shown.set_visible(true);
                source.set_visible(false);
            }
        });
        Some(page)
    }

    /// The definitions the notebook makes changed: each markdown output's page rendered again
    /// after them, `rel` the notebook, and each LaTeX output whose MathML they change typeset
    /// again in its place.
    pub fn redeclare(&self, rel: &str) {
        let declared = self.declared.borrow().clone();
        for (n, slot) in self.slots.borrow_mut().iter_mut().enumerate() {
            for part in &mut slot.parts {
                match part {
                    Part::Markdown(_, buffer, Some(page)) => {
                        let (start, end) = buffer.bounds();
                        page.render_after(rel, &buffer.text(&start, &end, false), &declared);
                    }
                    Part::Latex(latex, mathml) => {
                        let read = self.mathml(latex);
                        if read == *mathml {
                            continue;
                        }
                        // A LaTeX output is the one widget of its slot.
                        let widget = self.typeset(latex, read.as_deref());
                        let old = std::mem::replace(&mut slot.widgets[0], widget.clone());
                        self.widget.insert_child_after(&widget, Some(&old));
                        self.widget.remove(&old);
                        offer_copy(&widget, &copy_menu(n));
                        *mathml = read;
                    }
                    _ => {}
                }
            }
        }
    }

    /// Run `f` on each markdown output's rendered page.
    pub fn each_page(&self, f: &mut dyn FnMut(&Preview)) {
        for part in self.slots.borrow().iter().flat_map(|slot| &slot.parts) {
            if let Part::Markdown(_, _, Some(page)) = part {
                f(page);
            }
        }
    }

    /// The notebook's zoom changed: what is drawn at it is measured again, and an SVG drawn
    /// again at it.
    pub fn rezoom(&self) {
        if let Some(held) = self.held.borrow().as_ref() {
            held.queue_resize();
        }
        for slot in self.slots.borrow().iter() {
            for widget in &slot.widgets {
                widget.queue_resize();
            }
            for part in &slot.parts {
                if let Part::Picture { svg: true, .. } = part {
                    show_picture(part, false);
                }
            }
        }
    }

    /// The widgets in the placeholder's place, for what `cell` holds now; nothing once built.
    pub fn build(&self, cell: &NotebookCell) {
        let Some(held) = self.held.take() else {
            return;
        };
        self.widget.remove(&held);
        match cell.kind() {
            Kind::Code => cell
                .outputs()
                .iter()
                .for_each(|output| self.add(output, false)),
            _ => {
                for (mime, data) in pictures(cell.attachments()) {
                    self.slots.borrow_mut().push(Slot {
                        copy: Some(Copied::Picture),
                        ..Slot::default()
                    });
                    self.picture(mime, data, false);
                }
            }
        }
    }

    /// What is shown was cleared, as a run's first output takes the last run's place or
    /// `clear_output` asks: what is drawn in its place next is new, and fades in.
    pub fn mark_cleared(&self) {
        self.cleared.set(true);
    }

    /// How many outputs have faded in.
    #[cfg(feature = "bench")]
    pub fn faded(&self) -> usize {
        self.faded.get()
    }

    /// Dimmed while they are the last run's, a new run of their cell not having replaced them.
    pub fn set_stale(&self, on: bool) {
        match on {
            true => self.widget.add_css_class("stale"),
            false => self.widget.remove_css_class("stale"),
        }
    }

    /// Whether the outputs are dimmed as the last run's.
    #[cfg(feature = "bench")]
    pub fn is_stale(&self) -> bool {
        self.widget.has_css_class("stale")
    }

    /// The sizes the pictures show at, and the width of the outputs they are in.
    #[cfg(feature = "bench")]
    pub fn picture_sizes(&self) -> Vec<(i32, i32, i32)> {
        let slots = self.slots.borrow();
        let parts = slots.iter().flat_map(|slot| &slot.parts);
        let pictures = parts.filter_map(|part| match part {
            Part::Picture { picture, .. } => Some(picture.imp().picture.clone()),
            _ => None,
        });
        let of = self.widget.width();
        pictures.map(|p| (p.width(), p.height(), of)).collect()
    }

    /// Whether the outputs are still held.
    #[cfg(feature = "bench")]
    pub fn is_held(&self) -> bool {
        self.held.borrow().is_some()
    }

    /// Show `tail` in place of the outputs from the `from`th on; while they are held, the
    /// placeholder takes its shape. An output new to the box fades in; one drawn again in the
    /// place of the one it grew from, a stream with more text or a display updated, does not, and
    /// a plain stream changes only past the text it keeps.
    pub fn show(&self, from: usize, tail: &[Output]) {
        let cleared = self.cleared.take();
        if cleared {
            self.whole.borrow_mut().clear();
        }
        if let Some(held) = self.held.borrow().as_ref() {
            return held.show(from, tail);
        }
        if !cleared && let [Output::Stream { stderr, text }] = tail {
            let mut slots = self.slots.borrow_mut();
            if from + 1 == slots.len()
                && let Some(slot) = slots.last_mut()
                && let Some(Stream {
                    raw,
                    stderr: previous,
                    view,
                }) = slot.stream.as_mut()
                && previous == stderr
                && let Some((old, changes)) = plain_edit(raw, text)
            {
                let buffer = view.buffer();
                let at = |byte: usize| buffer.iter_at_offset(old[..byte].chars().count() as i32);
                // A view that hides its first lines wraps those it shows below, the rest as
                // they show.
                let whole = self.hides(view, from).is_none();
                for (range, piece) in changes {
                    let (mut start, mut end) = (at(range.start), at(range.end));
                    buffer.delete(&mut start, &mut end);
                    let from = start.offset();
                    buffer.insert(&mut start, piece);
                    let first = buffer.iter_at_offset(from).line();
                    if whole {
                        wrap::char_wrap(&buffer, first, start.line());
                    }
                }
                raw.clone_from(text);
                if let Some(Copied::Text(copy)) = &mut slot.copy {
                    *copy = plain(&core::carriage(text));
                }
                if let Some(first) = self.hide_head(view, shown(text), from) {
                    wrap::char_wrap(&buffer, first, buffer.line_count() - 1);
                }
                return;
            }
        }
        let (gone, shown) = {
            let mut slots = self.slots.borrow_mut();
            let shown = slots.len();
            (slots.split_off(from.min(shown)), shown)
        };
        for widget in gone.into_iter().flat_map(|slot| slot.widgets) {
            self.widget.remove(&widget);
        }
        for (n, output) in tail.iter().enumerate() {
            self.add(output, cleared || from + n >= shown);
        }
    }

    /// Put `widget` last, in the last output's slot.
    fn put(&self, widget: &impl IsA<gtk::Widget>) {
        self.widget.append(widget);
        if let Some(slot) = self.slots.borrow_mut().last_mut() {
            slot.widgets.push(widget.clone().upcast());
        }
    }

    fn keep(&self, part: Part) {
        if let Some(slot) = self.slots.borrow_mut().last_mut() {
            slot.parts.push(part);
        }
    }

    /// The outputs drawn as text: a stream, an error, plain text, JSON, markdown.
    pub fn text_views(&self) -> Vec<gtk::TextView> {
        let mut views = Vec::new();
        let mut child = self.widget.first_child();
        while let Some(widget) = child {
            if let Some(view) = widget.downcast_ref::<gtk::TextView>() {
                views.push(view.clone());
            }
            child = widget.next_sibling();
        }
        views
    }

    /// How many outputs are shown.
    #[cfg(feature = "bench")]
    pub fn shown(&self) -> usize {
        self.slots.borrow().len()
    }

    /// The first widget the `n`th output is drawn in.
    #[cfg(feature = "bench")]
    pub fn widget_of(&self, n: usize) -> Option<gtk::Widget> {
        self.slots.borrow().get(n)?.widgets.first().cloned()
    }

    #[cfg(feature = "bench")]
    pub fn counts(&self) -> Counts {
        let mut c = Counts::default();
        for slot in self.slots.borrow().iter() {
            let typeset = slot.widgets.iter().filter(|w| w.is::<math::FormulaView>());
            c.typeset += typeset.count();
        }
        for part in self.slots.borrow().iter().flat_map(|slot| &slot.parts) {
            match part {
                Part::Picture { recoloured, .. } => {
                    c.pictures += 1;
                    c.recoloured += usize::from(recoloured.get());
                }
                Part::Latex(..) => c.latex += 1,
                Part::Ansi(_) => c.ansi += 1,
                Part::Table => c.tables += 1,
                Part::Placeholder => c.placeholders += 1,
                Part::Markdown(..) => {}
            }
        }
        c
    }

    /// Draw `output` last, fading in when it is new (Motion: [`widgets::FADE_MS`]).
    fn add(&self, output: &Output, fade: bool) {
        self.slots.borrow_mut().push(Slot {
            copy: copied(output),
            ..Slot::default()
        });
        match output {
            Output::Stream { stderr, text } => {
                let view = self.text(&core::carriage(text), *stderr);
                if as_is(text) && matches!(bound::cut_lines(text), Cow::Borrowed(_)) {
                    self.slots.borrow_mut().last_mut().unwrap().stream = Some(Stream {
                        raw: text.clone(),
                        stderr: *stderr,
                        view,
                    });
                }
            }
            Output::Error {
                name,
                value,
                traceback,
            } => {
                self.text(&core::error_text(name, value, traceback), true);
            }
            Output::Data { items, .. } => match core::pick(items) {
                Some(Form::Picture { mime, data }) => self.picture(mime, data, fade),
                Some(Form::Table(table)) => self.table(&table),
                Some(Form::Markdown(text)) => self.markdown(text),
                Some(Form::Latex(tex)) => self.latex(tex),
                Some(Form::Json(text)) => {
                    self.text(&text, false);
                }
                Some(Form::Text(text)) => {
                    self.text(text, false);
                }
                None => self.placeholder(items),
            },
        }
        let slots = self.slots.borrow();
        if let Some(slot) = slots.last().filter(|slot| slot.copy.is_some()) {
            let menu = copy_menu(slots.len() - 1);
            slot.widgets.iter().for_each(|w| offer_copy(w, &menu));
        }
        if let Some(slot) = slots.last().filter(|_| fade) {
            #[cfg(feature = "bench")]
            self.faded.set(self.faded.get() + 1);
            // A picture fades in once it is decoded (`show_picture`).
            let drawn = slot.widgets.iter().filter(|w| !w.is::<Figure>());
            drawn.for_each(widgets::fade_in);
        }
    }

    /// Monospace text, its escape sequences turned into the terminal's colours; tinted as the
    /// terminal tints nothing, for stderr and a traceback.
    fn text(&self, text: &str, stderr: bool) -> gtk::TextView {
        let text = bound::cut_lines(text);
        let (plain, spans) = core::ansi(&text);
        let view = output_view(plain.trim_end_matches('\n'));
        if stderr {
            view.add_css_class("notebook-stderr");
        }
        if !spans.is_empty() {
            let buffer = view.buffer();
            let table = buffer.tag_table();
            for n in 0..16 {
                table.add(&gtk::TextTag::new(Some(&format!("ansi-{n}"))));
            }
            let bold = gtk::TextTag::builder()
                .name("ansi-bold")
                .weight(700)
                .build();
            table.add(&bold);
            let char_at = |byte: usize| plain[..byte.min(plain.len())].chars().count() as i32;
            for span in spans {
                let (start, end) = (
                    buffer.iter_at_offset(char_at(span.range.start)),
                    buffer.iter_at_offset(char_at(span.range.end)),
                );
                if let Some(n) = span.colour {
                    buffer.apply_tag_by_name(&format!("ansi-{n}"), &start, &end);
                }
                if span.bold {
                    buffer.apply_tag(&bold, &start, &end);
                }
            }
            paint_ansi(&view);
            self.keep(Part::Ansi(view.clone()));
        }
        let n = self.slots.borrow().len() - 1;
        let first = self.hide_head(&view, plain.trim_end_matches('\n'), n);
        let buffer = view.buffer();
        wrap::char_wrap(&buffer, first.unwrap_or(0), buffer.line_count() - 1);
        self.put(&view);
        view
    }

    /// The tag that hides text output `n`'s first lines in `view`, unless it is shown whole
    /// since Show All.
    fn hides(&self, view: &gtk::TextView, n: usize) -> Option<gtk::TextTag> {
        let tag = view.buffer().tag_table().lookup(HIDDEN)?;
        (!self.whole.borrow().contains(&n)).then_some(tag)
    }

    /// Hide all but the newest lines of text output `n`'s `view` while its text, `plain`, is past
    /// [`NEWEST`], a line in the view's top gutter saying how much is hidden and offering Show
    /// All, which lays the rest out a frame at a time ([`reveal`]); Copy Output takes all of it
    /// either way. Says which line it shows from, `None` for a view shown whole.
    fn hide_head(&self, view: &gtk::TextView, plain: &str, n: usize) -> Option<i32> {
        let buffer = view.buffer();
        let tag = self.hides(view, n)?;
        let head = newest(plain);
        let chars = head.map_or(0, |(at, _)| plain[..at].chars().count());
        let at = buffer.iter_at_offset(chars as i32);
        // Only the change, as a tag put on or taken off lays its range out again; the hidden
        // lines are always the text's first.
        let mut was = buffer.start_iter();
        if was.has_tag(&tag) {
            was.forward_to_tag_toggle(Some(&tag));
        }
        match was.cmp(&at) {
            Ordering::Less => buffer.apply_tag(&tag, &was, &at),
            Ordering::Greater => buffer.remove_tag(&tag, &at, &was),
            Ordering::Equal => {}
        }
        let Some((at, lines)) = head else {
            view.set_gutter(gtk::TextWindowType::Top, None::<&gtk::Widget>);
            return Some(0);
        };
        let first = lines as i32;
        let lines = match lines {
            1 => "1 line".to_string(),
            lines => format!("{lines} lines"),
        };
        let said = format!(
            "<span fgalpha=\"55%\">… {} ({lines}) above …</span>  <a href=\"all\">Show All</a>",
            glib::format_size(at as u64)
        );
        // GTK holds a gutter's widget in one of its own.
        let gutter = view.gutter(gtk::TextWindowType::Top);
        let label = gutter.and_then(|g| g.first_child());
        if let Some(label) = label.and_downcast::<gtk::Label>() {
            label.set_markup(&said);
            return Some(first);
        }
        let label = gtk::Label::builder()
            .label(said)
            .use_markup(true)
            .xalign(0.0)
            .build();
        let (whole, view_of) = (self.whole.clone(), view.downgrade());
        label.connect_activate_link(move |_, _| {
            if let Some(view) = view_of.upgrade() {
                whole.borrow_mut().insert(n);
                view.set_gutter(gtk::TextWindowType::Top, None::<&gtk::Widget>);
                view.add_tick_callback(|view, _| match reveal(&view.buffer()) {
                    true => glib::ControlFlow::Continue,
                    false => glib::ControlFlow::Break,
                });
            }
            glib::Propagation::Stop
        });
        view.set_gutter(gtk::TextWindowType::Top, Some(&label));
        Some(first)
    }

    fn picture(&self, mime: &str, data: &str, fade: bool) {
        let svg = mime == "image/svg+xml";
        let bytes = match svg {
            true => data.as_bytes().to_vec(),
            false => glib::base64_decode(data),
        };
        let picture = Figure::new(self.zoom.clone());
        // As large as it will show before it is decoded, so the cell does not grow then.
        if let Some(size) = picture_size(mime, data) {
            picture.set_own(size);
        }
        self.put(&picture);
        let part = Part::Picture {
            picture,
            bytes: Rc::new(bytes),
            svg,
            recoloured: Rc::default(),
        };
        show_picture(&part, fade);
        self.keep(part);
    }

    fn table(&self, table: &Table) {
        self.keep(Part::Table);
        let grid = gtk::Grid::builder()
            .column_spacing(18)
            .row_spacing(4)
            .build();
        grid.add_css_class("notebook-table");
        for cell in &table.cells {
            let label = gtk::Label::builder()
                .label(&cell.text)
                .selectable(true)
                .xalign(if cell.header { 0.0 } else { 1.0 })
                .build();
            if cell.header {
                label.add_css_class("heading");
            }
            grid.attach(
                &label,
                cell.col as i32,
                cell.row as i32,
                cell.cols as i32,
                cell.rows as i32,
            );
        }
        let scroller = gtk::ScrolledWindow::builder()
            .vscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .child(&grid)
            .build();
        self.put(&scroller);
        for note in &table.notes {
            let label = gtk::Label::builder()
                .label(note)
                .xalign(0.0)
                .selectable(true)
                .build();
            label.add_css_class("dimmed");
            self.put(&label);
        }
    }

    fn markdown(&self, text: &str) {
        let (view, buffer) = crate::editor::build(Flavour::Note(Syntax::Markdown), None, text);
        view.set_editable(false);
        view.set_cursor_visible(false);
        view.add_css_class("notebook-output");
        highlight::apply(&buffer, Syntax::Markdown, false);
        highlight::restyle(&buffer, &view);
        self.put(&view);
        let page = self.render_page(&view, text);
        if let (Some(page), Some(slot)) = (&page, self.slots.borrow_mut().last_mut()) {
            slot.widgets.push(page.widget().clone());
        }
        self.keep(Part::Markdown(view, buffer, page));
    }

    fn latex(&self, latex: &str) {
        let mathml = self.mathml(latex);
        self.put(&self.typeset(latex, mathml.as_deref()));
        self.keep(Part::Latex(latex.to_string(), mathml));
    }

    /// `latex`'s MathML, read after the definitions the notebook makes; `None` where it does not
    /// parse.
    fn mathml(&self, latex: &str) -> Option<String> {
        let (tex, display) = core::tex(latex);
        markdown::mathml(&format!("{}{tex}", self.declared.borrow()), display)
    }

    /// LaTeX output `latex` typeset from its `mathml`, else as its source.
    fn typeset(&self, latex: &str, mathml: Option<&str>) -> gtk::Widget {
        let display = core::tex(latex).1;
        match mathml.and_then(|mathml| math::formula_of(&self.widget, mathml, display, 16.0)) {
            Some(formula) => {
                let view = math::FormulaView::new(formula, self.zoom.clone());
                view.set_halign(gtk::Align::Start);
                view.upcast()
            }
            None => {
                let view = output_view(latex);
                let buffer = view.buffer();
                wrap::char_wrap(&buffer, 0, buffer.line_count() - 1);
                view.upcast()
            }
        }
    }

    /// One line naming what only a script could have shown.
    fn placeholder(&self, items: &[Item]) {
        self.keep(Part::Placeholder);
        let label = gtk::Label::builder()
            .label(core::placeholder(items))
            .xalign(0.0)
            .wrap(true)
            .build();
        label.add_css_class("dimmed");
        self.put(&label);
    }

    /// A new theme, or the Images switch turned: the pictures recoloured again and the colours of
    /// the text. A formula needs nothing: it paints in its widget's colour.
    pub fn restyle(&self) {
        for part in self.slots.borrow().iter().flat_map(|slot| &slot.parts) {
            match part {
                Part::Picture { .. } => show_picture(part, false),
                Part::Ansi(view) => paint_ansi(view),
                Part::Markdown(view, buffer, _) => {
                    crate::editor::sync_scheme(buffer);
                    highlight::restyle(buffer, view);
                }
                Part::Latex(..) | Part::Table | Part::Placeholder => {}
            }
        }
    }
}

/// The room between two outputs.
const SPACING: i32 = 6;

/// What renders a markdown output's text on a page of its own, `None` where it cannot.
pub type Render = Rc<dyn Fn(&str) -> Option<Preview>>;

/// The pictures a markdown cell carries: those of its attachments a widget draws.
fn pictures(attachments: &[core::Attachment]) -> impl Iterator<Item = (&str, &str)> {
    attachments
        .iter()
        .filter_map(|attachment| match core::pick(&attachment.items) {
            Some(Form::Picture { mime, data }) => Some((mime, data)),
            _ => None,
        })
}

/// The room an output will take, worked out without building it.
struct Shape {
    /// Its text, as lines of the outputs' monospace font that wrap at the width they are given.
    text: Option<String>,
    /// A picture's own size, which shows as [`shown_size`] says; `(0, 0)` for none.
    picture: (i32, i32),
    /// Room of a fixed height besides: a table's spacing.
    gaps: i32,
    /// The lines of its text that wrap by character ([`wrap::unbroken`]), found once, as Pango
    /// is asked of a long one.
    by_char: Vec<usize>,
}

/// `output`'s shape, in the form [`Outputs::add`] draws it. A table's rows and notes, markdown
/// and a formula are counted as lines of monospace text, which they are about as tall as.
fn shape(output: &Output) -> Shape {
    match output {
        Output::Stream { text, .. } => text_shape(&core::carriage(text)),
        Output::Error {
            name,
            value,
            traceback,
        } => text_shape(&core::error_text(name, value, traceback)),
        Output::Data { items, .. } => match core::pick(items) {
            Some(Form::Picture { mime, data }) => picture_shape((mime, data)),
            Some(Form::Table(table)) => {
                // A row a line, 4 px apart, and a line for each note under it.
                let lines = table.rows + table.notes.len();
                let gaps = 4 * (table.rows as i32 - 1).max(0) + SPACING * table.notes.len() as i32;
                Shape {
                    text: Some("\n".repeat(lines.saturating_sub(1))),
                    picture: (0, 0),
                    gaps,
                    by_char: Vec::new(),
                }
            }
            Some(Form::Markdown(text) | Form::Latex(text) | Form::Text(text)) => text_shape(text),
            Some(Form::Json(text)) => text_shape(&text),
            None => text_shape(""),
        },
    }
}

/// Text as [`Outputs::text`] shows it, its escape sequences gone: past [`NEWEST`], the line
/// saying what is hidden and the newest lines.
fn text_shape(text: &str) -> Shape {
    let mut text = plain(text);
    if let Some((at, _)) = newest(&text) {
        text = format!("\n{}", &text[at..]);
    }
    let lines = text.split('\n').enumerate();
    let by_char = lines
        .filter(|(_, line)| wrap::unbroken(line))
        .map(|(n, _)| n);
    Shape {
        by_char: by_char.collect(),
        text: Some(text),
        picture: (0, 0),
        gaps: 0,
    }
}

/// `text` as [`Outputs::text`] shows it: its escape sequences gone, and its last line breaks.
fn plain(text: &str) -> String {
    let (mut plain, _) = core::ansi(text);
    plain.truncate(plain.trim_end_matches('\n').len());
    plain
}

/// What Copy Output takes of `output` (user decision 2026-10-28): its picture, as an image, or
/// the text it shows without its colours, a stream's carriage returns played out, and a table as
/// its own plain text, pandas' or polars', else its cells a tab apart; `None` for what only a
/// script shows, which has no text to take.
fn copied(output: &Output) -> Option<Copied> {
    let text = match output {
        Output::Stream { text, .. } => core::carriage(text),
        Output::Error {
            name,
            value,
            traceback,
        } => core::error_text(name, value, traceback),
        Output::Data { items, .. } => match core::pick(items)? {
            Form::Picture { .. } => return Some(Copied::Picture),
            Form::Table(table) => match items.iter().find(|i| i.mime == "text/plain") {
                Some(Item {
                    data: core::Data::Text(text),
                    ..
                }) => text.clone(),
                _ => return Some(Copied::Text(table_text(&table))),
            },
            Form::Markdown(text) | Form::Latex(text) | Form::Text(text) => text.to_string(),
            Form::Json(text) => text,
        },
    };
    Some(Copied::Text(plain(&text)))
}

/// A table as text: a line a row, its cells a tab apart, a cell a span covers left empty, and
/// its notes after it.
fn table_text(table: &Table) -> String {
    let mut rows = vec![vec![""; table.cols]; table.rows];
    for cell in &table.cells {
        if let Some(at) = rows.get_mut(cell.row).and_then(|row| row.get_mut(cell.col)) {
            *at = &cell.text;
        }
    }
    let lines = rows.iter().map(|row| row.join("\t"));
    let lines: Vec<String> = lines.chain(table.notes.iter().cloned()).collect();
    lines.join("\n")
}

/// The menu that copies the `n`th output: its own on a picture or a formula, a section of GTK's
/// on a text view or a table's labels ([`offer_copy`]).
fn copy_menu(n: usize) -> gio::Menu {
    let item = gio::MenuItem::new(Some("Copy Output"), None);
    item.set_action_and_target_value(Some("output.copy"), Some(&(n as u32).to_variant()));
    let menu = gio::Menu::new();
    menu.append_item(&item);
    menu
}

/// Copy Output joins the menu GTK gives a text view, or a selectable label, of its own, so a
/// right-click there has one menu: GTK's Copy for the selection, and this for the whole output.
fn offer_copy(widget: &gtk::Widget, menu: &gio::Menu) {
    if let Some(view) = widget.downcast_ref::<gtk::TextView>() {
        return view.set_extra_menu(Some(menu));
    }
    if let Some(label) = widget
        .downcast_ref::<gtk::Label>()
        .filter(|l| l.is_selectable())
    {
        label.set_extra_menu(Some(menu));
    }
    let mut child = widget.first_child();
    while let Some(c) = child {
        offer_copy(&c, menu);
        child = c.next_sibling();
    }
}

/// A right-click on an output that has no menu of its own, a picture, a formula or the room
/// around a table's cells, pops up [`copy_menu`] there. One with a menu of its own claims the
/// press before it gets here.
fn menu_click(slots: &Rc<RefCell<Vec<Slot>>>) -> gtk::GestureClick {
    let click = gtk::GestureClick::builder()
        .button(gdk::BUTTON_SECONDARY)
        .build();
    let slots = Rc::downgrade(slots);
    click.connect_pressed(move |click, _, x, y| {
        let (Some(outputs), Some(slots)) = (click.widget(), slots.upgrade()) else {
            return;
        };
        let picked = outputs.pick(x, y, gtk::PickFlags::DEFAULT);
        // The output's own widget, the one the box holds, that the press is in.
        let hit = std::iter::successors(picked, |w| w.parent())
            .find(|w| w.parent().as_ref() == Some(&outputs));
        let n = slots.borrow().iter().position(|slot| {
            slot.copy.is_some() && hit.as_ref().is_some_and(|hit| slot.widgets.contains(hit))
        });
        if let Some(n) = n {
            click.set_state(gtk::EventSequenceState::Claimed);
            let at = gdk::Rectangle::new(x as i32, y as i32, 1, 1);
            widgets::popup_menu(&outputs, &copy_menu(n), Some(at));
        }
    });
    click
}

/// `output.copy`, which puts the output its target counts to on the clipboard.
fn copy_action(outputs: &gtk::Box, slots: &Rc<RefCell<Vec<Slot>>>) -> gio::SimpleActionGroup {
    let copy = gio::SimpleAction::new("copy", Some(glib::VariantTy::UINT32));
    let (outputs, slots) = (outputs.downgrade(), Rc::downgrade(slots));
    copy.connect_activate(move |_, target| {
        let n = target.and_then(u32::from_variant);
        let (Some(outputs), Some(slots), Some(n)) = (outputs.upgrade(), slots.upgrade(), n) else {
            return;
        };
        let slots = slots.borrow();
        let Some(slot) = slots.get(n as usize) else {
            return;
        };
        match &slot.copy {
            Some(Copied::Text(text)) => outputs.clipboard().set_text(text),
            Some(Copied::Picture) => {
                let picture = slot.parts.iter().find_map(|part| match part {
                    Part::Picture { bytes, svg, .. } => Some((bytes.to_vec(), *svg)),
                    _ => None,
                });
                if let Some((bytes, svg)) = picture {
                    copy_picture(&outputs, bytes, svg);
                }
            }
            None => {}
        }
    });
    let group = gio::SimpleActionGroup::new();
    group.add_action(&copy);
    group
}

/// Put a picture on the clipboard as its data is, not recoloured as it shows: decoded, or an SVG
/// drawn at the display's scale, on a worker.
fn copy_picture(outputs: &gtk::Box, bytes: Vec<u8>, svg: bool) {
    let (clipboard, scale) = (outputs.clipboard(), outputs.scale_factor().max(1));
    glib::spawn_future_local(async move {
        let shown = crate::work::off_thread("notebook picture", move || {
            look::show_bytes(&bytes, svg, look::Look::paper(), scale, 1.0).ok()
        })
        .await
        .flatten();
        if let Some((shown, _)) = shown {
            clipboard.set_texture(&shown.texture);
        }
    });
}

/// A picture, of its own size.
fn picture_shape((mime, data): (&str, &str)) -> Shape {
    Shape {
        text: None,
        picture: picture_size(mime, data).unwrap_or((0, 0)),
        gaps: 0,
        by_char: Vec::new(),
    }
}

/// How many rows `line` takes wrapped at `fit` columns, as pango wraps a text view's words: as
/// many to a row as fit, the spaces after them hanging past its end, and a word wider than a row
/// broken between its characters; a line `by_char` between any two characters.
fn rows(line: &str, fit: u32, by_char: bool) -> u32 {
    if by_char {
        return (line.width() as u32).div_ceil(fit).max(1);
    }
    let (mut rows, mut used) = (1, 0);
    for word in line.split_inclusive(' ') {
        let glyphs = word.trim_end_matches(' ');
        let width = glyphs.width() as u32;
        if used > 0 && used + width > fit {
            rows += 1;
            used = 0;
        }
        let broken = width.saturating_sub(1) / fit;
        rows += broken;
        used += width - broken * fit + (word.len() - glyphs.len()) as u32;
    }
    rows
}

/// A picture's own size, read from its header without decoding it: a PNG's first chunk, a
/// JPEG's frame header, an SVG's root.
fn picture_size(mime: &str, data: &str) -> Option<(i32, i32)> {
    match mime {
        "image/svg+xml" => svg_size(data),
        // A PNG's size is in its first 24 bytes; a JPEG's comes after its metadata.
        "image/png" => png_size(&glib::base64_decode(data.get(..32).unwrap_or(data))),
        _ => jpeg_size(&glib::base64_decode(data.get(..1 << 16).unwrap_or(data))),
    }
}

/// The width and height in a PNG's header chunk.
fn png_size(head: &[u8]) -> Option<(i32, i32)> {
    let int = |at: usize| Some(i32::from_be_bytes(head.get(at..at + 4)?.try_into().ok()?));
    (head.get(12..16)? == b"IHDR").then_some((int(16)?, int(20)?))
}

/// The width and height in a JPEG's frame header (a marker `C0`–`CF` but for `C4`, `C8` and
/// `CC`), the segments before it stepped over by their lengths.
fn jpeg_size(bytes: &[u8]) -> Option<(i32, i32)> {
    let int = |at: usize| {
        Some(i32::from(u16::from_be_bytes(
            bytes.get(at..at + 2)?.try_into().ok()?,
        )))
    };
    let mut at = 2;
    while bytes.starts_with(&[0xFF, 0xD8]) && *bytes.get(at)? == 0xFF {
        let marker = *bytes.get(at + 1)?;
        if (0xC0..=0xCF).contains(&marker) && ![0xC4, 0xC8, 0xCC].contains(&marker) {
            return Some((int(at + 7)?, int(at + 5)?));
        }
        at += 2 + int(at + 2)? as usize;
    }
    None
}

/// An SVG's size as librsvg gives it: its root's `width` and `height` in pixels or points, else
/// its `viewBox`'s.
fn svg_size(svg: &str) -> Option<(i32, i32)> {
    let root = &svg[svg.find("<svg")?..];
    let root = &root[..root.find('>')?];
    let attribute = |name: &str| {
        let (at, _) = root
            .match_indices(name)
            .find(|(at, _)| root[..*at].ends_with(char::is_whitespace))?;
        let value = root[at + name.len()..].strip_prefix('=')?;
        let quote = value.chars().next()?;
        let value = &value[1..];
        Some(&value[..value.find(quote)?])
    };
    let pixels = |length: &str| match length.trim() {
        l if l.ends_with("pt") => l[..l.len() - 2].parse::<f64>().ok().map(|n| n * 4.0 / 3.0),
        l => l.trim_end_matches("px").parse::<f64>().ok(),
    };
    let (w, h) = match (
        attribute("width").and_then(pixels),
        attribute("height").and_then(pixels),
    ) {
        (Some(w), Some(h)) => (w, h),
        _ => {
            let view = attribute("viewBox")?;
            let mut numbers = view
                .split(|c: char| c.is_whitespace() || c == ',')
                .filter(|n| !n.is_empty())
                .skip(2)
                .map(str::parse::<f64>);
            (numbers.next()?.ok()?, numbers.next()?.ok()?)
        }
    };
    Some((w.round() as i32, h.round() as i32))
}

glib::wrapper! {
    /// A cell's outputs before they are built: as tall as they will be at the width it is given
    /// and the notebook's zoom, and as wide as their widest picture would be, so nothing moves
    /// when they are built.
    pub struct Held(ObjectSubclass<imp::Held>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Held {
    fn new(shapes: Vec<Shape>, zoom: Rc<Cell<f64>>) -> Held {
        let held: Held = glib::Object::new();
        // The text views' font: their class, and `monospace` until a notebook's font is set.
        held.add_css_class("notebook-output");
        held.add_css_class("monospace");
        held.imp().shapes.replace(shapes);
        held.imp().zoom.replace(zoom);
        held
    }

    /// Take the shape of `tail` from the `from`th output on.
    fn show(&self, from: usize, tail: &[Output]) {
        let mut shapes = self.imp().shapes.borrow_mut();
        shapes.truncate(from);
        shapes.extend(tail.iter().map(shape));
        drop(shapes);
        self.queue_resize();
    }

    /// How tall the outputs are at `width`: their lines wrapped at as many columns of the font as
    /// fit, each as tall as a text view rounds it, their pictures as they show at `width`, their
    /// fixed parts, and the room between them.
    fn height(&self, width: i32) -> i32 {
        let shapes = self.imp().shapes.borrow();
        if shapes.is_empty() {
            return 0;
        }
        let (column, line) = self.create_pango_layout(Some("0")).size();
        // A text view wraps a pixel short of its width, which it keeps for the cursor.
        let fit = match width > 1 && column > 0 {
            true => ((width - 1) * pango::SCALE / column).max(1) as u32,
            false => u32::MAX,
        };
        let scale = i64::from(pango::SCALE);
        let tall = |shape: &Shape| -> i32 {
            let Some(text) = &shape.text else {
                return 0;
            };
            let each = text.split('\n').enumerate().map(|(n, l)| {
                let rows = rows(l, fit, shape.by_char.binary_search(&n).is_ok());
                (i64::from(rows) * i64::from(line) + scale / 2) / scale
            });
            each.sum::<i64>() as i32
        };
        let zoom = self.imp().zoom.borrow().get();
        let parts: i32 = shapes
            .iter()
            .map(|s| tall(s) + shown_size(s.picture, zoom, width).1 + s.gaps)
            .sum();
        parts + SPACING * (shapes.len() as i32 - 1)
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Held {
        pub(super) shapes: RefCell<Vec<Shape>>,
        pub(super) zoom: RefCell<Rc<Cell<f64>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Held {
        const NAME: &'static str = "AccentHeldOutputs";
        type Type = super::Held;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Held {}

    impl WidgetImpl for Held {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            match orientation {
                // As narrow as a picture may shrink to, as wide as the widest shows.
                gtk::Orientation::Horizontal => {
                    let zoom = self.zoom.borrow().get();
                    let shapes = self.shapes.borrow();
                    let widths = shapes
                        .iter()
                        .map(|s| shown_size(s.picture, zoom, i32::MAX).0);
                    (0, widths.max().unwrap_or(0), -1, -1)
                }
                _ => {
                    let size = self.obj().height(for_size);
                    (size, size, -1, -1)
                }
            }
        }
    }
}

/// What the text view of a plain stream shows of its old text, and the changes to it, the later
/// first.
type Changes<'a, 'b> = (&'a str, Vec<(std::ops::Range<usize>, &'b str)>);

/// How the text view of a plain stream goes from `old` to `new` ([`bound::diff`]).
fn plain_edit<'a, 'b>(old: &'a str, new: &'b str) -> Option<Changes<'a, 'b>> {
    if !as_is(old) || !as_is(new) {
        return None;
    }
    let (old, new) = (shown(old), shown(new));
    Some((old, bound::diff(old, new)))
}

/// Whether a stream's text view shows its text as it is: no colours, and no carriage return
/// but one at its end, which says only that its last line is written over next.
fn as_is(text: &str) -> bool {
    !text
        .strip_suffix('\r')
        .unwrap_or(text)
        .contains(['\r', '\u{1b}'])
}

/// What the text view of a plain stream shows of its text.
fn shown(text: &str) -> &str {
    text.strip_suffix('\r')
        .unwrap_or(text)
        .trim_end_matches('\n')
}

/// The most of a text output's text a view lays out, its newest lines: the notebook laid itself
/// out again after each part of a megabyte the view laid out, 5.3 s of the main thread for a
/// hundred lines of 10,000 characters (`ACCENT_BENCH_KERNEL`'s `long_lines`, 2026-12-12), and
/// each such line takes Pango 10–15 ms, which the view spends on all it shows in one frame. The
/// rest waits for Show All (user decision 2026-12-13), and is laid out then.
const NEWEST: usize = 16 << 10;

/// The tag that hides the lines of a text output before its newest ([`NEWEST`]): GTK lays out
/// no line its text view hides whole.
const HIDDEN: &str = "hidden";

/// Show the first lines a text output still hides, whole lines of about [`NEWEST`] characters
/// and at least one, wrapped as they show: as much as the view first laid out, once a frame, so
/// Show All lays a long output out over as many frames, from its top, where its line was, down,
/// and what is shown above stays where it is; the kernel drill's hundred lines of 10,000
/// characters took one frame 1.3–1.7 s all at once, and take frames of 0.15 s at most so, over
/// 4–6 s (2026-12-15). `false` once nothing is hidden. The tag stays in the table, which taking it
/// out of lays the whole text out again, a frame of 1.2–1.9 s for those lines.
fn reveal(buffer: &gtk::TextBuffer) -> bool {
    let Some(tag) = buffer.tag_table().lookup(HIDDEN) else {
        return false;
    };
    let mut start = buffer.start_iter();
    if !start.has_tag(&tag) && !start.forward_to_tag_toggle(Some(&tag)) {
        return false;
    }
    // Hidden whole lines, each run of them starting and ending where a line does.
    let mut end = start;
    end.forward_to_tag_toggle(Some(&tag));
    let mut until = start;
    until.forward_chars(NEWEST as i32);
    until.set_line_offset(0);
    if until <= start {
        until = start;
        until.forward_line();
    }
    let until = until.min(end);
    wrap::char_wrap(buffer, start.line(), until.line() - 1);
    buffer.remove_tag(&tag, &start, &until);
    true
}

/// Where the newest whole lines of `text` that fit in [`NEWEST`] bytes start, else its last line,
/// which holds at most [`bound::LINE`] characters, and how many lines come before; `None` for a
/// text that fits whole or is one line.
fn newest(text: &str) -> Option<(usize, usize)> {
    let over = text.len().checked_sub(NEWEST).filter(|&over| over > 0)?;
    let bytes = text.as_bytes();
    let at = match bytes[over..].iter().position(|&b| b == b'\n') {
        Some(n) => over + n + 1,
        None => bytes[..over].iter().rposition(|&b| b == b'\n')? + 1,
    };
    Some((at, text[..at].matches('\n').count()))
}

/// A read-only monospace view of `text`, selectable, which wraps once it is realized: GTK's
/// realize lays out the caret's line before the view has a width, a character a row when it
/// wraps, and Pango takes 8 s to wrap a 10,000-character word so (ISSUES.md). The lines its
/// caller gives [`wrap::char_wrap`] wrap between any two characters if [`wrap::unbroken`]: the
/// lines it shows, as Pango is asked of each long one.
fn output_view(text: &str) -> gtk::TextView {
    let view = gtk::TextView::builder()
        .editable(false)
        .cursor_visible(false)
        .monospace(true)
        .build();
    view.add_css_class("notebook-output");
    let buffer = view.buffer();
    buffer.set_text(text);
    let by_char = gtk::TextTag::new(Some(wrap::CHAR_WRAP));
    buffer.tag_table().add(&by_char);
    let hidden = gtk::TextTag::builder().name(HIDDEN).invisible(true).build();
    buffer.tag_table().add(&hidden);
    // After GTK's own realize, which a signal handler follows.
    view.connect_realize(move |view| {
        view.set_wrap_mode(gtk::WrapMode::WordChar);
        by_char.set_wrap_mode(gtk::WrapMode::Char);
    });
    view
}

/// The terminal's sixteen colours on `view`'s tags, for the theme in force.
fn paint_ansi(view: &gtk::TextView) {
    let palette = theme::terminal_palette(adw::StyleManager::default().is_dark());
    let table = view.buffer().tag_table();
    for (n, hex) in palette.iter().enumerate() {
        if let (Some(tag), Ok(colour)) =
            (table.lookup(&format!("ansi-{n}")), gdk::RGBA::parse(*hex))
        {
            tag.set_foreground_rgba(Some(&colour));
        }
    }
}

/// How wide a picture is shown at most at 100 %, in pixels.
const MAX_WIDTH: i32 = 720;

/// How large a picture `w` by `h` shows at `zoom` in `width`: at its own size, as Jupyter shows a
/// picture, scaled as the notebook's text is, but no wider than a column of text nor than `width`.
fn shown_size((w, h): (i32, i32), zoom: f64, width: i32) -> (i32, i32) {
    let zoomed = |n: i32| f64::from(n) * zoom;
    let shown = zoomed(w)
        .min(zoomed(MAX_WIDTH))
        .min(f64::from(width.max(0)));
    match w {
        0 => (0, zoomed(h).round() as i32),
        w => (
            shown.round() as i32,
            (f64::from(h) * shown / f64::from(w)).round() as i32,
        ),
    }
}

glib::wrapper! {
    /// A picture as large as it shows ([`shown_size`]) in the width it is given, its height
    /// following its width; until it is decoded, as large as its header says it will be.
    pub struct Figure(ObjectSubclass<figure::Figure>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Figure {
    fn new(zoom: Rc<Cell<f64>>) -> Figure {
        let figure: Figure = glib::Object::new();
        figure.imp().zoom.replace(zoom);
        figure
    }

    /// The picture's own size, in pixels at 100 %.
    fn set_own(&self, size: (i32, i32)) {
        self.imp().own.set(size);
        self.queue_resize();
    }

    fn set_paintable(&self, paintable: &gdk::Paintable) {
        self.imp().picture.set_paintable(Some(paintable));
    }

    fn zoom(&self) -> f64 {
        self.imp().zoom.borrow().get()
    }
}

mod figure {
    use super::*;

    pub struct Figure {
        pub(super) picture: gtk::Picture,
        pub(super) own: Cell<(i32, i32)>,
        pub(super) zoom: RefCell<Rc<Cell<f64>>>,
    }

    impl Default for Figure {
        fn default() -> Self {
            Figure {
                picture: gtk::Picture::builder()
                    .can_shrink(true)
                    .content_fit(gtk::ContentFit::Contain)
                    .build(),
                own: Cell::default(),
                zoom: RefCell::default(),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Figure {
        const NAME: &'static str = "AccentNotebookFigure";
        type Type = super::Figure;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Figure {
        fn constructed(&self) {
            self.parent_constructed();
            self.picture.set_parent(&*self.obj());
        }

        fn dispose(&self) {
            self.picture.unparent();
        }
    }

    impl WidgetImpl for Figure {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let (own, zoom) = (self.own.get(), self.zoom.borrow().get());
            match orientation {
                gtk::Orientation::Horizontal => (0, shown_size(own, zoom, i32::MAX).0, -1, -1),
                // With no width, as short as at its narrowest and as tall as at its widest: a box
                // of the cell's takes the shortest a row can be from this, and the picture at full
                // size made a narrow cell's shortest taller than it is tall (GtkBoxLayout).
                _ if for_size < 0 => (
                    shown_size(own, zoom, 0).1,
                    shown_size(own, zoom, i32::MAX).1,
                    -1,
                    -1,
                ),
                _ => {
                    let h = shown_size(own, zoom, for_size).1;
                    (h, h, -1, -1)
                }
            }
        }

        /// At the start of the width it is given, as large as it shows there.
        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let (w, h) = shown_size(self.own.get(), self.zoom.borrow().get(), width);
            self.picture
                .size_allocate(&gtk::Allocation::new(0, 0, w, h.min(height)), -1);
        }
    }
}

/// Decode and recolour a picture on a worker, then show it, fading it in for a `fade`; a picture
/// that is not one stays empty.
fn show_picture(part: &Part, fade: bool) {
    let Part::Picture {
        picture,
        bytes,
        svg,
        recoloured,
    } = part
    else {
        return;
    };
    let (bytes, svg, look) = (bytes.clone(), *svg, look::Look::now());
    let (scale, zoom) = (picture.scale_factor().max(1), picture.zoom());
    let data = bytes.to_vec();
    let (picture, recoloured) = (picture.downgrade(), recoloured.clone());
    glib::spawn_future_local(async move {
        let shown = crate::work::off_thread("notebook picture", move || {
            look::show_bytes(&data, svg, look, scale, zoom).ok()
        })
        .await
        .flatten();
        let (Some(picture), Some((shown, changed))) = (picture.upgrade(), shown) else {
            return;
        };
        let paintable = shown.paintable();
        picture.set_own((paintable.intrinsic_width(), paintable.intrinsic_height()));
        if fade {
            widgets::fade_in(&picture);
        }
        picture.set_paintable(&paintable);
        recoloured.set(changed);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_stream_changes_where_its_shown_text_does() {
        let edit = |old, new| plain_edit(old, new).map(|(_, changes)| changes);
        assert_eq!(
            edit("first\n", "first\nsecond\n"),
            Some(vec![(5..5, "\nsecond")])
        );
        assert_eq!(edit("first\n", "first\n\n"), Some(vec![(5..5, "")]));
        assert_eq!(edit("é 1%\r", "é 2%\r"), Some(vec![(3..5, "2%")]));
        assert_eq!(edit("first", "first\rnext"), None);
        assert_eq!(edit("first", "first\u{1b}[31mnext"), None);
    }

    #[test]
    fn a_picture_is_sized_from_its_header() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend([0, 0, 5, 160, 0, 0, 3, 132, 8, 6, 0, 0, 0]);
        let png = glib::base64_encode(&png);
        assert_eq!(picture_size("image/png", &png), Some((1440, 900)));
        assert_eq!(shown_size((1440, 900), 1.0, i32::MAX), (720, 450));
        assert_eq!(
            shown_size((300, 200), 2.0, i32::MAX),
            (600, 400),
            "scaled as the text is"
        );
        assert_eq!(
            shown_size((1440, 900), 2.0, 1000),
            (1000, 625),
            "no wider than the cell"
        );
        // A JFIF segment, then the frame header: 160 high, 240 wide.
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 16];
        jpeg.extend([0; 14]);
        jpeg.extend([0xFF, 0xC0, 0, 17, 8, 0, 160, 0, 240, 3]);
        let jpeg = glib::base64_encode(&jpeg);
        assert_eq!(picture_size("image/jpeg", &jpeg), Some((240, 160)));
        let svg = |root: &str| picture_size("image/svg+xml", &format!("<?xml?>\n<svg {root}>"));
        assert_eq!(
            svg(r#"stroke-width="2" width="160" height="90""#),
            Some((160, 90))
        );
        assert_eq!(svg(r#"width="460.8pt" height="345.6pt""#), Some((614, 461)));
        assert_eq!(svg(r#"width="100%" viewBox='0 0 100 50'"#), Some((100, 50)));
    }

    #[test]
    fn text_is_shaped_and_wrapped_as_it_shows() {
        let stream = Output::Stream {
            stderr: false,
            text: "\u{1b}[31mred\u{1b}[0m\n50%\r100%\n".into(),
        };
        assert_eq!(shape(&stream).text.as_deref(), Some("red\n100%"));
        assert_eq!(rows("", 4, false), 1);
        assert_eq!(rows("aaa bbb ccc", 7, false), 2);
        assert_eq!(rows("abcdefghij", 4, false), 3);
        assert_eq!(rows("全角 全角", 4, false), 2);
        // A line wrapped by character fills its label's row too.
        assert_eq!(rows(&format!("x = {}", "y".repeat(1_045)), 100, true), 11);
    }

    /// A text output past what a view lays out shows its newest whole lines, under the line
    /// saying how many are hidden.
    #[test]
    fn a_long_text_shows_its_newest_lines() {
        let line = format!("{}\n", "x".repeat(999));
        let text = line.repeat(20);
        assert_eq!(newest(text.trim_end()), Some((4_000, 4)));
        assert_eq!(newest(&line.repeat(16)), None);
        // A last line longer than all a view shows is shown alone.
        let long = format!("{line}{}", "y".repeat(20_000));
        assert_eq!(newest(&long), Some((1_000, 1)));
        let stream = Output::Stream {
            stderr: false,
            text: text.clone(),
        };
        let shown = format!("\n{}", &text[4_000..text.len() - 1]);
        assert_eq!(shape(&stream).text, Some(shown));
    }

    #[test]
    fn an_output_is_copied_as_the_text_it_shows_or_its_picture() {
        let text = |text: &str| Some(Copied::Text(text.to_string()));
        let stream = Output::Stream {
            stderr: false,
            text: "\u{1b}[31mred\u{1b}[0m\n50%\r100%\n".into(),
        };
        assert_eq!(copied(&stream), text("red\n100%"));
        let error = Output::Error {
            name: "ZeroDivisionError".into(),
            value: "division by zero".into(),
            traceback: vec![
                "\u{1b}[0;31mZeroDivisionError\u{1b}[0m Traceback".into(),
                "\u{1b}[0;31mZeroDivisionError\u{1b}[0m: division by zero".into(),
            ],
        };
        assert_eq!(
            copied(&error),
            text("ZeroDivisionError Traceback\nZeroDivisionError: division by zero")
        );
        let data = |mime: &str, data: &str| Output::Data {
            count: None,
            items: vec![Item {
                mime: mime.into(),
                data: core::Data::Text(data.into()),
            }],
        };
        assert_eq!(
            copied(&data("image/svg+xml", "<svg/>")),
            Some(Copied::Picture)
        );
        let html = "<table><thead><tr><th></th><th>a</th></tr></thead>\
                    <tbody><tr><th>0</th><td>1</td></tr></tbody></table><p>1 rows × 1 columns</p>";
        assert_eq!(
            copied(&data("text/html", html)),
            text("\ta\n0\t1\n1 rows × 1 columns"),
            "a table with no plain text of its own"
        );
        let mut frame = data("text/html", html);
        if let Output::Data { items, .. } = &mut frame {
            items.push(Item {
                mime: "text/plain".into(),
                data: core::Data::Text("   a\n0  1".into()),
            });
        }
        assert_eq!(copied(&frame), text("   a\n0  1"), "pandas' own text");
        assert_eq!(copied(&data("application/vnd.widget+json", "{}")), None);
    }
}

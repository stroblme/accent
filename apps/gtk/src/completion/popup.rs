//! Completion rows and selected documentation in a popover above the text.
//!
//! The non-autohiding, unfocusable popover leaves keyboard and pointer control with the view.
//! Rows handle clicks before the list can move focus; `editor::keys` supplies keyboard input.
//!
//! GTK 4.22 does not shrink a presented popover with its content (ISSUES.md), so size changes
//! reposition it through [`present`].

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};

use super::rank::MAX_ROWS;

/// Documentation width cap in characters, narrower than standalone hover
/// because it sits beside the completion list.
const DOC_WIDTH: i32 = 48;

/// Popover/row left padding and icon/gap width from CSS
/// (`build::install_chrome_css`), used to align labels under typed text.
pub(crate) const CONTENTS_PADDING: i32 = 4;
pub(crate) const ROW_PADDING: i32 = 6;
const ICON_ROOM: i32 = 16 + 6;

/// CSS row padding and minimum text height for sizing before GTK layout.
pub(crate) const ROW_PADDING_Y: i32 = 3;
pub(crate) const ROW_TEXT_MIN: i32 = 20;

/// One row as the list draws it.
pub(super) struct Row {
    pub label: String,
    /// The label's characters what was typed matched, by character index.
    pub bold: Vec<u32>,
    pub detail: Option<String>,
    /// `None` hides the kind icon: a list of plain words has nothing for one to tell apart.
    pub icon: Option<&'static str>,
}

pub(super) struct Popup {
    popover: gtk::Popover,
    store: gio::ListStore,
    selection: gtk::SingleSelection,
    list: gtk::ListView,
    rows: gtk::ScrolledWindow,
    pane: gtk::Box,
    doc_scroll: gtk::ScrolledWindow,
    doc: gtk::Label,
    /// Zoomed editor font for row labels, explicitly carried into the popover
    /// because CSS does not inherit it from the view.
    font: Rc<RefCell<Option<pango::FontDescription>>>,
    /// Maximum width during this popup session, avoiding jumps as typing
    /// narrows the rows.
    widest: Rc<Cell<i32>>,
    /// The frame callback measuring the rows as laid out, while one is waiting for a frame.
    measure: Rc<RefCell<Option<gtk::TickCallbackId>>>,
    /// Told that the selection moved, unless `quiet`: [`Popup::show`] tells it once itself.
    selected: Rc<dyn Fn()>,
    quiet: Rc<Cell<bool>>,
}

impl Popup {
    /// The popup over `view`. `accept` is told the row clicked, `selected` that the selection
    /// moved, by key or otherwise.
    pub(super) fn new(
        view: &impl IsA<gtk::Widget>,
        accept: impl Fn(u32) + 'static,
        selected: impl Fn() + 'static,
    ) -> Popup {
        let font: Rc<RefCell<Option<pango::FontDescription>>> = Rc::default();
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let selection = gtk::SingleSelection::builder()
            .model(&store)
            .autoselect(false)
            .can_unselect(true)
            .build();
        let selected: Rc<dyn Fn()> = Rc::new(selected);
        let quiet = Rc::new(Cell::new(false));
        let (told, hush) = (selected.clone(), quiet.clone());
        selection.connect_selected_notify(move |_| {
            if !hush.get() {
                told();
            }
        });
        let list = gtk::ListView::builder()
            .model(&selection)
            .factory(&factory(Rc::new(accept), font.clone()))
            .can_focus(false)
            .focusable(false)
            .build();
        list.add_css_class("navigation-sidebar");
        // The row column takes whatever width the documentation leaves: the popover is at least
        // the CSS's 240 px and keeps the widest it has been, and narrower rows would leave a gap.
        // Its width is the widest row it has shown ([`measure_later`]), never what the list asks:
        // the list builds rows far past the eight on screen and asks for the widest of them.
        // External, as only then is that width held to `max-content-width`.
        let rows = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::External)
            .propagate_natural_height(true)
            .propagate_natural_width(true)
            .hexpand(true)
            .can_focus(false)
            .child(&list)
            .build();
        crate::widgets::smooth_wheel(&rows);

        let doc = gtk::Label::builder()
            .use_markup(true)
            .wrap(true)
            .wrap_mode(pango::WrapMode::WordChar)
            .max_width_chars(DOC_WIDTH)
            .xalign(0.0)
            .yalign(0.0)
            .build();
        doc.add_css_class("doc");
        let doc_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .propagate_natural_width(true)
            .can_focus(false)
            .child(&doc)
            .build();
        crate::widgets::smooth_wheel(&doc_scroll);
        let pane = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        pane.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        pane.append(&doc_scroll);
        pane.set_visible(false);

        let content = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        content.append(&rows);
        content.append(&pane);
        // Start-aligned, so the popover's left edge goes where it points rather than its middle.
        let popover = gtk::Popover::builder()
            .autohide(false)
            .has_arrow(false)
            .can_focus(false)
            .position(gtk::PositionType::Bottom)
            .halign(gtk::Align::Start)
            .child(&content)
            .build();
        popover.add_css_class("accent-completion");
        popover.set_parent(view);
        let widest: Rc<Cell<i32>> = Rc::default();
        let measure: Rc<RefCell<Option<gtk::TickCallbackId>>> = Rc::default();
        // A row scrolled into view may be wider than any shown before it.
        rows.vadjustment().connect_value_changed(glib::clone!(
            #[weak]
            popover,
            #[weak]
            list,
            #[weak]
            rows,
            #[weak]
            doc_scroll,
            #[strong]
            widest,
            #[strong]
            measure,
            move |_| measure_later(&popover, &list, &rows, &doc_scroll, &widest, &measure)
        ));
        Popup {
            popover,
            store,
            selection,
            list,
            rows,
            pane,
            doc_scroll,
            doc,
            font,
            widest,
            measure,
            selected,
            quiet,
        }
    }

    pub(super) fn is_shown(&self) -> bool {
        self.popover.is_mapped()
    }

    /// Show nonempty `rows` at view rectangle `at`, preserving `selected`.
    /// Reject empty lists because GDK treats a 0 px popover as a critical.
    pub(super) fn show(&self, at: gdk::Rectangle, rows: Vec<Row>, selected: Option<u32>) {
        if rows.is_empty() {
            return self.hide();
        }
        let font = self
            .popover
            .parent()
            .and_then(|view| view.pango_context().font_description());
        self.doc
            .set_attributes(font.as_ref().map(font_attrs).as_ref());
        self.font.replace(font);
        // Sized before it is presented, which is the size it will have.
        self.estimate();
        self.rows
            .set_vscrollbar_policy(scrollbar(rows.len() > MAX_ROWS as usize));
        let icons = rows.iter().any(|row| row.icon.is_some());
        let objects: Vec<glib::BoxedAnyObject> =
            rows.into_iter().map(glib::BoxedAnyObject::new).collect();
        // Replacing the rows drops the selection, and hearing so would put the documentation away
        // and bring it back in one turn: presented at two sizes in a turn, the popover can be laid
        // out at the first while needing the second, which GTK answers by popping it down
        // (ISSUES.md). So the selection is told once, where it ends up.
        let before = self.selected();
        self.quiet.set(true);
        self.store.splice(0, self.store.n_items(), &objects);
        self.select(selected);
        self.quiet.set(false);
        if before.is_some() || selected.is_some() {
            (self.selected)();
        }
        let inset = CONTENTS_PADDING + ROW_PADDING + if icons { ICON_ROOM } else { 0 };
        self.popover.set_offset(-inset, 0);
        // No wider than the rows it has shown, until the rows now on screen are measured.
        self.rows.set_max_content_width(self.widest.get());
        self.popover.set_pointing_to(Some(&at));
        if !self.popover.is_visible() {
            self.popover.popup();
        }
        self.measure();
    }

    /// Estimate initial height from [`MAX_ROWS`], font line height and CSS
    /// padding before row allocation.
    fn estimate(&self) {
        let font = self.font.borrow();
        let metrics = self.popover.pango_context().metrics(font.as_ref(), None);
        let text = (metrics.height() + pango::SCALE - 1) / pango::SCALE;
        let row = text.max(ROW_TEXT_MIN) + 2 * ROW_PADDING_Y;
        set_tall(&self.rows, &self.doc_scroll, row * MAX_ROWS as i32);
    }

    /// After the next frame, use measured row heights up to [`MAX_ROWS`]
    /// and retain maximum width; present again only if dimensions changed.
    fn measure(&self) {
        measure_later(
            &self.popover,
            &self.list,
            &self.rows,
            &self.doc_scroll,
            &self.widest,
            &self.measure,
        );
    }

    pub(super) fn hide(&self) {
        if let Some(waiting) = self.measure.take() {
            waiting.remove();
        }
        if self.popover.is_visible() {
            self.popover.popdown();
        }
        self.pane.set_visible(false);
        self.widest.set(0);
        self.rows.set_size_request(-1, -1);
    }

    /// Point the popup at `at` again, the text having scrolled under it.
    pub(super) fn point(&self, at: gdk::Rectangle) {
        self.popover.set_pointing_to(Some(&at));
    }

    pub(super) fn len(&self) -> u32 {
        self.store.n_items()
    }

    pub(super) fn selected(&self) -> Option<u32> {
        Some(self.selection.selected()).filter(|&i| i != gtk::INVALID_LIST_POSITION)
    }

    pub(super) fn select(&self, row: Option<u32>) {
        self.selection
            .set_selected(row.unwrap_or(gtk::INVALID_LIST_POSITION));
        if let Some(row) = row {
            self.list.scroll_to(row, gtk::ListScrollFlags::NONE, None);
        }
    }

    /// Set selected-row docs as Pango markup or hide with `None`, then
    /// present the resized popover again.
    pub(super) fn set_doc(&self, markup: Option<&str>) {
        if let Some(markup) = markup {
            self.doc.set_markup(markup);
            crate::wrap::fit_label(&self.doc, pango::WrapMode::WordChar);
            self.doc.set_size_request(-1, -1);
            let (_, wide, _, _) = self.doc.measure(gtk::Orientation::Horizontal, -1);
            // Held at the width it asks for: start-aligned, the popover is laid out at the least
            // width that fits the rows' height, which wrapped the text a word a line beside a
            // narrow list and left the rest of its surface unpainted.
            self.doc.set_size_request(wide, -1);
            let (_, tall, _, _) = self.doc.measure(gtk::Orientation::Vertical, wide);
            self.doc_scroll
                .set_vscrollbar_policy(scrollbar(tall > self.doc_scroll.max_content_height()));
        }
        self.pane.set_visible(markup.is_some());
        present(&self.popover);
    }

    /// The documentation pane's text, while it shows.
    #[cfg(feature = "bench")]
    pub(super) fn doc(&self) -> Option<String> {
        self.pane.is_visible().then(|| self.doc.text().to_string())
    }

    /// The rows' labels as they read, first to last: what a drill prints.
    #[cfg(feature = "bench")]
    pub(super) fn labels(&self) -> Vec<String> {
        (0..self.store.n_items())
            .filter_map(|i| self.store.item(i).and_downcast::<glib::BoxedAnyObject>())
            .map(|row| row.borrow::<Row>().label.clone())
            .collect()
    }
}

impl Drop for Popup {
    /// A popover parented by hand stays parented until it is unparented by hand.
    fn drop(&mut self) {
        self.popover.unparent();
    }
}

/// [`Popup::measure`], for the popup's parts: after the next frame, the rows' height up to
/// [`MAX_ROWS`], and the widest row on screen it has had.
fn measure_later(
    popover: &gtk::Popover,
    list: &gtk::ListView,
    rows: &gtk::ScrolledWindow,
    doc: &gtk::ScrolledWindow,
    widest: &Rc<Cell<i32>>,
    measure: &Rc<RefCell<Option<gtk::TickCallbackId>>>,
) {
    if let Some(waiting) = measure.take() {
        waiting.remove();
    }
    let (popover, rows, doc, widest, waiting) = (
        popover.clone(),
        rows.clone(),
        doc.clone(),
        widest.clone(),
        measure.clone(),
    );
    let id = list.add_tick_callback(move |list, _| {
        let Some(row) = list.first_child().filter(|row| row.height() > 0) else {
            return glib::ControlFlow::Continue;
        };
        // At no width: a row is one line whatever its width, and the width it was given can
        // be less than a row just bound to it needs, which GTK warns about.
        let (_, tall, _, _) = row.measure(gtk::Orientation::Vertical, -1);
        let mut changed = set_tall(&rows, &doc, tall * MAX_ROWS as i32);
        let wide = widest_shown(list, &rows);
        if wide > widest.get() {
            widest.set(wide);
            rows.set_max_content_width(wide);
            rows.set_size_request(wide, -1);
            changed = true;
        }
        if changed {
            present(&popover);
        }
        waiting.take();
        glib::ControlFlow::Break
    });
    measure.replace(Some(id));
}

/// The widest of `list`'s rows that `rows` shows, as each would be laid out.
fn widest_shown(list: &gtk::ListView, rows: &gtk::ScrolledWindow) -> i32 {
    let mut widest = 0;
    let mut row = list.first_child();
    while let Some(at) = row {
        // The rows the list built beyond the view are its children too, hidden.
        let shown = at.is_child_visible()
            && at
                .compute_bounds(rows)
                .is_some_and(|b| b.y() < rows.height() as f32 && b.y() + b.height() > 0.0);
        if shown {
            widest = widest.max(at.measure(gtk::Orientation::Horizontal, -1).1);
        }
        row = at.next_sibling();
    }
    widest
}

/// Present `popover` again where it points, which is what fits it to its content.
fn present(popover: &gtk::Popover) {
    let (pointed, at) = popover.pointing_to();
    if pointed && popover.is_visible() {
        popover.set_pointing_to(Some(&at));
    }
}

/// Show a vertical scrollbar only when content exceeds the height cap.
/// A potentially visible scrollbar otherwise forces tiny lists or
/// one-line docs to roughly two rows tall.
fn scrollbar(overflows: bool) -> gtk::PolicyType {
    match overflows {
        true => gtk::PolicyType::Automatic,
        false => gtk::PolicyType::Never,
    }
}

/// Cap the list and the documentation beside it at `tall` pixels; whether that changed it.
fn set_tall(rows: &gtk::ScrolledWindow, doc: &gtk::ScrolledWindow, tall: i32) -> bool {
    let changed = rows.max_content_height() != tall;
    if changed {
        rows.set_max_content_height(tall);
        doc.set_max_content_height(tall);
    }
    changed
}

/// A label's attributes setting it in `font`.
fn font_attrs(font: &pango::FontDescription) -> pango::AttrList {
    let attrs = pango::AttrList::new();
    attrs.insert(pango::AttrFontDesc::new(font));
    attrs
}

/// Reusable row widgets: kind icon, label and dimmed detail. Click accepts;
/// binding only updates displayed state.
fn factory(
    accept: Rc<dyn Fn(u32)>,
    font: Rc<RefCell<Option<pango::FontDescription>>>,
) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        item.set_focusable(false);
        item.set_activatable(false);
        let icon = gtk::Image::new();
        icon.add_css_class("kind");
        // Cut short only while it is wider than the rows shown so far, which a row scrolled into
        // view is for a frame; built but not shown, it would otherwise widen the popup's least
        // width to its own and push its detail out of sight.
        let label = gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(pango::EllipsizeMode::End)
            .build();
        let detail = gtk::Label::builder()
            .xalign(1.0)
            .ellipsize(pango::EllipsizeMode::End)
            .max_width_chars(32)
            .build();
        detail.add_css_class("detail");
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row.append(&icon);
        row.append(&label);
        row.append(&detail);
        // Claimed on the press, so the list never selects the row on its own, which would also
        // move the keyboard into it.
        let click = gtk::GestureClick::new();
        let accept = accept.clone();
        click.connect_pressed(glib::clone!(
            #[weak]
            item,
            move |gesture, _, _, _| {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                accept(item.position());
            }
        ));
        row.add_controller(click);
        item.set_child(Some(&row));
    });
    factory.connect_bind(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let (Some(object), Some(row)) = (
            item.item().and_downcast::<glib::BoxedAnyObject>(),
            item.child(),
        ) else {
            return;
        };
        let data = object.borrow::<Row>();
        let icon = row.first_child().and_downcast::<gtk::Image>();
        let label = icon
            .as_ref()
            .and_then(|i| i.next_sibling())
            .and_downcast::<gtk::Label>();
        let detail = label
            .as_ref()
            .and_then(|l| l.next_sibling())
            .and_downcast::<gtk::Label>();
        let (Some(icon), Some(label), Some(detail)) = (icon, label, detail) else {
            return;
        };
        let font = font.borrow();
        icon.set_visible(data.icon.is_some());
        icon.set_icon_name(data.icon);
        label.set_text(&data.label);
        label.set_attributes(Some(&bold(&data.label, &data.bold, font.as_ref())));
        detail.set_text(data.detail.as_deref().unwrap_or(""));
        detail.set_attributes(font.as_ref().map(font_attrs).as_ref());
        detail.set_visible(data.detail.is_some());
    });
    factory
}

/// `label` in `font`, bold over its characters at `at`, which Pango wants as byte ranges.
fn bold(label: &str, at: &[u32], font: Option<&pango::FontDescription>) -> pango::AttrList {
    let attrs = font.map(font_attrs).unwrap_or_default();
    for (i, (byte, c)) in label.char_indices().enumerate() {
        if at.binary_search(&(i as u32)).is_ok() {
            let mut weight = pango::AttrInt::new_weight(pango::Weight::Bold);
            weight.set_start_index(byte as u32);
            weight.set_end_index((byte + c.len_utf8()) as u32);
            attrs.insert(weight);
        }
    }
    attrs
}

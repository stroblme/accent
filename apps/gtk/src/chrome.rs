//! Focus mode's fading chrome: the edits and keys that fade it, what fades, and what brings it
//! back.

use super::*;

impl App {
    /// Fade chrome and keep a preview tab after typing in its active view.
    ///
    /// Reloads, background edits and loading replacements are not user typing, so they must
    /// not trigger focus mode or change preview status.
    pub fn on_edit(&self, tab: &Rc<Tab>) {
        if !tab.view.has_focus() || tab.is_loading() {
            return;
        }
        // Where the edit is. Consecutive keystrokes in one paragraph coalesce into one entry, so
        // typing leaves a mark rather than hundreds (`panes::coalesces`).
        self.mark_page(&tab.page);
        self.hide_chrome();
        self.promote(&tab.page);
    }

    /// Fade chrome on document-navigation keys heard before focused widgets.
    /// Completion-popup arrows and presentation mode are excluded because they have separate UI ownership.
    pub fn on_key(&self, key: gdk::Key, state: gdk::ModifierType) {
        if self.presenting.get().is_some() {
            return;
        }
        let Some(focus) = self.focused() else {
            return;
        };
        let editor = self
            .open_tabs()
            .into_iter()
            .find(|tab| tab.view.upcast_ref::<gtk::Widget>() == &focus);
        let preview = || {
            let mut focused = false;
            self.each_preview(|p| focused |= p.focus_target() == &focus);
            focused
        };
        // A notebook cell's editor, and whether its completion popup is up.
        let cell = self.active_notebook().and_then(|nb| nb.popup_in(&focus));
        let surface = match editor {
            Some(tab) if tab.popup_shown() => return,
            Some(_) => Surface::Text,
            None if cell == Some(true) => return,
            None if cell == Some(false) => Surface::Text,
            None if self.pdfs().iter().any(|pdf| pdf.key_target() == focus) => Surface::Pdf,
            None if preview() => Surface::Preview,
            None => return,
        };
        if navigates(key, state, surface) {
            self.hide_chrome();
        }
    }

    /// `Root` and `GtkWindow` both spell this `focus`, so the window's one is named here once.
    pub(crate) fn focused(&self) -> Option<gtk::Widget> {
        gtk::prelude::GtkWindowExt::focus(&self.window)
    }

    /// Apply focus mode: None preserves chrome, Medium fades chrome, and High also fades
    /// dividers, inactive panes and text away from the caret.
    pub fn hide_chrome(&self) {
        let level = self.config.borrow().focus_mode;
        if level == FocusMode::None || self.chrome_hidden.get() || self.chrome_busy() {
            return;
        }
        self.chrome_hidden.set(true);
        for widget in self.chrome() {
            widget.add_css_class("chrome-hidden");
        }
        // And the lines the scrolled windows draw against the bars, which would stay behind
        // (`.bars-hidden` in `install_chrome_css`).
        self.window.add_css_class("bars-hidden");
        if level != FocusMode::High {
            return;
        }
        // The lines between the panes too, which would otherwise frame the panes that are
        // receding (`.dividers-hidden`).
        self.window.add_css_class("dividers-hidden");
        let active = self.pane();
        // A pane showing the preview of the note being written is read alongside it.
        let beside = |pane: &Pane| {
            self.rendered_in(pane)
                .zip(self.active())
                .is_some_and(|(rendered, tab)| rendered.is_of(&tab.page))
        };
        for pane in self.panes.borrow().iter() {
            if !Rc::ptr_eq(pane, &active) && !beside(pane) {
                pane.widget().add_css_class("chrome-away");
            }
        }
        if let Some(tab) = self.active() {
            tab.set_fade(true);
        }
        if let Some(notebook) = self.active_notebook() {
            notebook.set_fade(true);
        }
    }

    /// Put back everything [`App::hide_chrome`] can have faded, at whatever level it was faded.
    pub fn show_chrome(&self) {
        // Presentation owns the chrome while it lasts: a pointer that crosses the window must not
        // undo it, or the mode is useless.
        if self.presenting.get().is_some() || !self.chrome_hidden.replace(false) {
            return;
        }
        for widget in self.chrome() {
            widget.remove_css_class("chrome-hidden");
        }
        self.window.remove_css_class("bars-hidden");
        self.window.remove_css_class("dividers-hidden");
        for pane in self.panes.borrow().iter() {
            pane.widget().remove_css_class("chrome-away");
        }
        for tab in self.open_tabs() {
            tab.set_fade(false);
        }
        for notebook in self.notebooks() {
            notebook.set_fade(false);
        }
    }

    /// What fades at Medium: both header bars, the status bar, every pane's tab bar, the
    /// sidebar's panes, the minimaps, the comparisons' title-row buttons and the notebooks' cell
    /// buttons and add strips.
    fn chrome(&self) -> Vec<gtk::Widget> {
        let mut chrome: Vec<gtk::Widget> = vec![
            self.sidebar_header.clone().upcast(),
            self.header.clone().upcast(),
            self.statusbar.widget().clone(),
        ];
        chrome.extend(self.panes.borrow().iter().map(|p| p.bar.clone().upcast()));
        chrome.extend(self.sidebar.get().map(|s| s.widget().clone()));
        chrome.extend(self.open_tabs().iter().map(|t| t.minimap().clone()));
        let hosted = self.open_tabs().into_iter().filter_map(|t| t.hosted());
        chrome.extend(hosted.flat_map(|h| h.controls()));
        chrome.extend(self.diffs().iter().flat_map(|d| d.controls()));
        chrome.extend(self.notebooks().iter().flat_map(|n| n.chrome()));
        chrome
    }

    /// Suspend fading for unanswered dialogs, banners and popovers.
    /// Find bars remain visible with unveiled matches while surrounding text fades.
    fn chrome_busy(&self) -> bool {
        if self.window.visible_dialog().is_some() {
            return true;
        }
        let in_popover = self
            .focused()
            .is_some_and(|w| w.ancestor(gtk::Popover::static_type()).is_some());
        in_popover || self.active().is_some_and(|tab| tab.banner.is_revealed())
    }
}

/// What brings the faded chrome back: the pointer moving, a scroll and the focus moving.
pub(crate) fn wire_chrome(app: &Rc<App>) {
    // Chrome comes back on pointer motion, on Escape and whenever focus moves; hover alone must
    // never be the way back, or a keyboard-only user is stuck (DESIGN.md).
    //
    // GTK also emits `motion` when the widget under a *stationary* pointer changes, which typing
    // does every time the text reflows past it, Return most of all. So compare against the last
    // position and ignore an event that did not actually move the pointer, or the chrome pops
    // back on the first newline.
    let motion = gtk::EventControllerMotion::new();
    let last: Cell<Option<(f64, f64)>> = Cell::new(None);
    motion.connect_motion(glib::clone!(
        #[weak]
        app,
        move |_, x, y| {
            if last.replace(Some((x, y))) != Some((x, y)) {
                app.show_chrome();
                app.hover_status(Some((x, y)));
            }
        }
    ));
    motion.connect_leave(glib::clone!(
        #[weak]
        app,
        move |_| app.hover_status(None)
    ));
    app.window.add_controller(motion);
    // A wheel or touchpad scroll is the reader looking around the document rather than writing
    // in it, so the chrome comes back — a touchpad scroll need not move the pointer at all.
    // Capture phase, so a scroller that takes the event on its way down cannot hide it; the
    // event goes on to it untouched. The keyboard's scroll chords are actions and stay typing.
    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
    scroll.set_propagation_phase(gtk::PropagationPhase::Capture);
    scroll.connect_scroll(glib::clone!(
        #[weak]
        app,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, _, _| {
            app.show_chrome();
            glib::Propagation::Proceed
        }
    ));
    app.window.add_controller(scroll);

    // But not from one cell of the notebook in front into another, which is a step through it as
    // Down is through a note, or a chord's, Run Cell and Advance's or Insert Cell Below's.
    let focused: RefCell<Option<glib::WeakRef<gtk::Widget>>> = RefCell::default();
    app.window.connect_notify_local(
        Some("focus-widget"),
        glib::clone!(
            #[weak]
            app,
            move |window, _| {
                let now = gtk::prelude::GtkWindowExt::focus(window);
                let was = focused.replace(now.as_ref().map(|w| w.downgrade()));
                let in_cell = |w: Option<gtk::Widget>| {
                    let notebook = app.active_notebook();
                    w.zip(notebook)
                        .is_some_and(|(w, nb)| nb.popup_in(&w).is_some())
                };
                if !(in_cell(was.and_then(|w| w.upgrade())) && in_cell(now)) {
                    app.show_chrome();
                }
            }
        ),
    );
}

/// What has the keyboard when a key may be a step through a document.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    /// An editor tab's text: a note, code or a CSV.
    Text,
    Pdf,
    /// A rendered note: a preview tab, or a note presented.
    Preview,
}

/// Whether `key` navigates `surface`: arrows, Home/End and Page Up/Down with Shift or Ctrl,
/// plus Space and PDF n/p on reading surfaces. Alt/Super denote commands; lock modifiers do not matter.
pub fn navigates(key: gdk::Key, state: gdk::ModifierType, surface: Surface) -> bool {
    use gdk::{Key, ModifierType as M};
    if state.intersects(M::ALT_MASK | M::SUPER_MASK | M::META_MASK | M::HYPER_MASK) {
        return false;
    }
    match key {
        Key::Up | Key::Down | Key::Left | Key::Right => true,
        Key::KP_Up | Key::KP_Down | Key::KP_Left | Key::KP_Right => true,
        Key::Home | Key::End | Key::Page_Up | Key::Page_Down => true,
        Key::KP_Home | Key::KP_End | Key::KP_Page_Up | Key::KP_Page_Down => true,
        Key::space | Key::KP_Space => surface != Surface::Text,
        // `Primary+N` is New Note, and a capital is Shift.
        Key::n | Key::p => {
            surface == Surface::Pdf
                && !state.intersects(crate::platform::PRIMARY_MODIFIER | M::CONTROL_MASK)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::{Surface, navigates};
    use gtk::gdk::{Key, ModifierType as M};

    /// The caret keys step through every document with any mix of Shift and Ctrl and none of Alt,
    /// and the reading keys only through one that is read.
    #[test]
    fn a_step_through_the_document_is_a_caret_key_or_a_reading_one() {
        let chords = [
            M::empty(),
            M::SHIFT_MASK,
            crate::platform::PRIMARY_MODIFIER,
            crate::platform::PRIMARY_MODIFIER | M::SHIFT_MASK,
            M::LOCK_MASK,
        ];
        for key in [Key::Up, Key::Right, Key::Home, Key::Page_Down, Key::KP_End] {
            for state in chords {
                assert!(navigates(key, state, Surface::Text), "{key:?} {state:?}");
                assert!(navigates(key, state, Surface::Preview), "{key:?} {state:?}");
            }
            assert!(
                !navigates(key, M::ALT_MASK, Surface::Text),
                "Back and Forward"
            );
            assert!(!navigates(key, M::ALT_MASK | M::SHIFT_MASK, Surface::Pdf));
        }
        assert!(
            !navigates(Key::space, M::empty(), Surface::Text),
            "a space is typed"
        );
        assert!(navigates(Key::space, M::SHIFT_MASK, Surface::Preview));
        assert!(navigates(Key::space, M::empty(), Surface::Pdf));
        assert!(navigates(Key::n, M::empty(), Surface::Pdf));
        assert!(
            !navigates(Key::n, crate::platform::PRIMARY_MODIFIER, Surface::Pdf),
            "New Note"
        );
        assert!(!navigates(Key::n, M::CONTROL_MASK, Surface::Pdf));
        assert!(!navigates(Key::n, M::empty(), Surface::Preview));
        assert!(!navigates(Key::a, M::empty(), Surface::Pdf));
        assert!(!navigates(Key::Return, M::empty(), Surface::Text));
    }
}

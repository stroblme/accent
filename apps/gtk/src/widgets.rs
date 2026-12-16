//! Shared empty states, scrollers, label factories, fades, progress pulses, search debounces,
//! handler slots, display CSS providers and the focus's selected text, keeping pane construction
//! consistent.

use adw::prelude::*;
use gtk::{gdk, gio, glib, pango};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

/// Build a compact empty state for narrow panes.
///
/// AdwStatusPage's `.compact` reduces icon, title and margins compared with a window-sized
/// status page.
pub(crate) fn status_page(icon: &str, title: &str, description: &str) -> adw::StatusPage {
    let page = adw::StatusPage::builder()
        .icon_name(icon)
        .title(title)
        .description(description)
        .vexpand(true)
        .build();
    page.add_css_class("compact");
    page
}

/// Height-filling list scroller without horizontal scrolling; rows ellipsize instead.
pub(crate) fn scroller(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    let scroller = gtk::ScrolledWindow::builder()
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(child)
        .build();
    smooth_wheel(&scroller);
    scroller
}

/// How long a wheel notch takes to scroll: GTK's own easing of a page key or a scrollbar press
/// (`ANIMATION_DURATION` in `gtkscrolledwindow.c`), so the wheel and the keys move alike.
pub(crate) const WHEEL_MS: u32 = 200;

/// Ease each mouse-wheel notch on `scroller` over [`WHEEL_MS`] instead of GTK's jump, notches in
/// quick succession adding up to one target. The [`Wheel`] returned lets a widget beside the
/// scroller, the minimap, ease the same scroll.
///
/// GTK 4 moves a wheel notch's whole step at once. Only the wheel is eased: a touchpad's pixel
/// deltas already scroll smoothly, Shift scrolls sideways and Control zooms, all left to GTK.
/// Alt scrolls a screenful a notch, wheel or touchpad ([`Wheel::alt`]).
/// On the scroller in bubble phase: what is inside it hears the wheel first (a scroller of its
/// own, a diagram's page turn, Alt's paging of a PDF or a diagram), and of one widget's
/// controllers GTK runs the last added first, so this one is ahead of the scroller's own. At an
/// edge the wheel goes on to GTK, for its overshoot and for any scroller around this one.
///
/// A list (`GtkListView`) keeps its scroll in whole pixels, so a touchpad's scroll also needs
/// help there: GTK adds each delta to the value the list rounded down, which lost a slow scroll
/// down and sped one up ([`holds`]). The value GTK asked for is put back before it adds the next
/// ([`Wheel::touchpad`]).
pub(crate) fn smooth_wheel(scroller: &gtk::ScrolledWindow) -> Wheel {
    // What the easing last gave the adjustment: any other value, a list's rounding aside, is
    // another scroll (a page turned, the caret followed, a heading jumped to), which takes over,
    // as it does from GTK's easing.
    // Given by `configure` rather than `set_value`, which would stop an easing GTK's text view
    // begins meanwhile (to the caret, a page key) before it moved anything, and win instead.
    // The adjustment is read at each step: a comparison's columns are given a shared one later.
    // ponytail: one easing per scroller, so a wheel crossing from one column to the other within
    // a notch's 200 ms stops the first column's easing where the second's starts.
    let set = Rc::new(Cell::new(f64::NAN));
    let target = adw::CallbackAnimationTarget::new(glib::clone!(
        #[weak]
        scroller,
        #[strong]
        set,
        move |value| {
            let adj = scroller.vadjustment();
            if holds(&adj, set.get()) && adj.lower() + adj.page_size() <= adj.upper() {
                adj.configure(
                    value,
                    adj.lower(),
                    adj.upper(),
                    adj.step_increment(),
                    adj.page_increment(),
                    adj.page_size(),
                );
                set.set(adj.value());
            }
        }
    ));
    let animation = adw::TimedAnimation::new(scroller, 0.0, 0.0, WHEEL_MS, target);
    animation.set_easing(adw::Easing::EaseOutCubic);
    let wheel = Wheel {
        scroller: scroller.downgrade(),
        animation,
        set,
        asked: Rc::new(Cell::new(f64::NAN)),
        landing: Rc::new(Cell::new(false)),
        alt: Rc::new(Cell::new(0.0)),
    };
    // A list keeps its scroller's adjustment, so the one there now is the one to watch.
    scroller.vadjustment().connect_value_changed({
        let (asked, landing) = (wheel.asked.clone(), wheel.landing.clone());
        move |adj| {
            if landing.take() {
                asked.set(adj.value());
            }
        }
    });
    let notches = wheel.clone();
    let controller = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    controller.connect_scroll(move |controller, _, dy| {
        if let Some(taken) = notches.alt(controller, dy) {
            return taken;
        }
        if controller.unit() != gdk::ScrollUnit::Wheel {
            notches.touchpad();
            return glib::Propagation::Proceed;
        }
        let left = gdk::ModifierType::SHIFT_MASK
            | gdk::ModifierType::CONTROL_MASK
            | crate::platform::PRIMARY_MODIFIER;
        match !controller.current_event_state().intersects(left) && notches.notch(dy) {
            true => glib::Propagation::Stop,
            false => glib::Propagation::Proceed,
        }
    });
    let ended = wheel.clone();
    controller.connect_scroll_end(move |_| ended.alt.set(0.0));
    scroller.add_controller(controller);
    wheel
}

/// Stop the scrolled window `widget` scrolls in, or is, coasting, after a fling or back off an
/// edge, ahead of a zoom. GTK coasts in the pixels of the layout it began in and writes them back
/// every frame over any value of ours, so a zoom made during it lands at the old offset at the new
/// scale, somewhere else in the document. A touchpad's pinch can begin with one: libinput may take
/// up to its first 300 ms for a two-finger scroll, whose end sets GTK coasting. Turning kinetic
/// scrolling off is the only public way to stop it, and it goes straight back on.
pub(crate) fn stop_coasting(widget: &impl IsA<gtk::Widget>) {
    if let Some(scroller) = widget
        .ancestor(gtk::ScrolledWindow::static_type())
        .and_downcast::<gtk::ScrolledWindow>()
        && scroller.is_kinetic_scrolling()
    {
        scroller.set_kinetic_scrolling(false);
        scroller.set_kinetic_scrolling(true);
    }
}

/// [`smooth_wheel`] on every scroller under `root`, for a libadwaita dialog that builds its own:
/// Preferences, Keyboard Shortcuts and About.
pub(crate) fn smooth_wheels(root: &gtk::Widget) {
    let mut child = root.first_child();
    while let Some(widget) = child {
        if let Some(scroller) = widget.downcast_ref::<gtk::ScrolledWindow>() {
            smooth_wheel(scroller);
        }
        smooth_wheels(&widget);
        child = widget.next_sibling();
    }
}

/// A scroller's eased wheel, from [`smooth_wheel`].
#[derive(Clone)]
pub struct Wheel {
    scroller: glib::WeakRef<gtk::ScrolledWindow>,
    animation: adw::TimedAnimation,
    set: Rc<Cell<f64>>,
    /// What GTK's touchpad scroll last asked of the adjustment, recorded as it lands.
    asked: Rc<Cell<f64>>,
    landing: Rc<Cell<bool>>,
    /// What Alt's wheel has scrolled short of a notch (`zoom::wheel_steps`).
    alt: Rc<Cell<f64>>,
}

impl Wheel {
    /// Ease `dy` notches on from where the last is headed; false where the scroller has no room
    /// that way, or scrolls only sideways.
    pub(crate) fn notch(&self, dy: f64) -> bool {
        let Some((adj, from, easing)) = self.headed() else {
            return false;
        };
        let to = wheel_target(from, dy, adj.lower(), adj.upper(), adj.page_size());
        self.ease(&adj, from, to, easing)
    }

    /// Alt's wheel, `None` unless Alt is held alone: a screenful a notch, as far as Page Down
    /// scrolls (the adjustment's page increment), eased as a notch is, and a touchpad's 40 px a
    /// notch (`zoom::wheel_steps`). At an edge it goes on, as a notch does, before it counts.
    pub(crate) fn alt(
        &self,
        wheel: &gtk::EventControllerScroll,
        dy: f64,
    ) -> Option<glib::Propagation> {
        let state = wheel.current_event_state();
        let others = gdk::ModifierType::SHIFT_MASK
            | gdk::ModifierType::CONTROL_MASK
            | crate::platform::PRIMARY_MODIFIER;
        if !state.contains(gdk::ModifierType::ALT_MASK) || state.intersects(others) {
            self.alt.set(0.0);
            return None;
        }
        let room = self.headed().filter(|(adj, from, easing)| {
            *easing
                || match dy > 0.0 {
                    true => *from < adj.upper() - adj.page_size(),
                    false => *from > adj.lower(),
                }
        });
        let Some((adj, from, easing)) = room else {
            self.alt.set(0.0);
            return Some(glib::Propagation::Proceed);
        };
        let pages = crate::zoom::wheel_steps(&self.alt, dy, wheel.unit());
        if pages != 0 {
            let to = (from + f64::from(pages) * adj.page_increment())
                .min(adj.upper() - adj.page_size())
                .max(adj.lower());
            self.ease(&adj, from, to, easing);
        }
        Some(glib::Propagation::Stop)
    }

    /// The scroller's adjustment and where it is headed, an easing's target while one runs, and
    /// whether one does; `None` where the scroller scrolls only sideways.
    fn headed(&self) -> Option<(gtk::Adjustment, f64, bool)> {
        let scroller = self
            .scroller
            .upgrade()
            .filter(|s| s.vscrollbar_policy() != gtk::PolicyType::Never)?;
        let adj = scroller.vadjustment();
        let easing =
            self.animation.state() == adw::AnimationState::Playing && holds(&adj, self.set.get());
        let from = match easing {
            true => self.animation.value_to(),
            false => adj.value(),
        };
        Some((adj, from, easing))
    }

    /// Ease `adj` from `from`, where it is headed, on to `to`; false where that moves nothing.
    fn ease(&self, adj: &gtk::Adjustment, from: f64, to: f64, easing: bool) -> bool {
        // On its way to the edge already: a notch more is taken, and changes nothing.
        if easing && to == from {
            return true;
        }
        if to == adj.value() {
            return false;
        }
        // Stops an easing of GTK's own under way, as GTK's own wheel does, and moves nothing.
        adj.set_value(adj.value());
        self.set.set(adj.value());
        self.animation.set_value_from(adj.value());
        self.animation.set_value_to(to);
        self.animation.play();
        true
    }

    /// Ahead of GTK adding a touchpad's delta, which its handler does right after this one: put
    /// back the value it asked for last, which a list rounded down ([`holds`]), and record the
    /// one it asks for now.
    pub(crate) fn touchpad(&self) {
        let asked = self.asked.replace(f64::NAN);
        if let Some(adj) = self.scroller.upgrade().map(|s| s.vadjustment())
            && adj.value() != asked
            && holds(&adj, asked)
        {
            adj.set_value(asked);
        }
        self.landing.set(true);
    }
}

/// Whether `adj` still holds `value`, which a scroll of ours gave it, or another scroll has moved
/// it since. A list (`GtkListView`) keeps whole pixels: it rounds the value down at its next
/// layout, and putting its anchor back can take a pixel more (`gtk_list_base_update_adjustments`),
/// which read as another scroll and stopped a notch's easing after its first frame.
fn holds(adj: &gtk::Adjustment, value: f64) -> bool {
    (adj.value() - value).abs() < 2.0
}

/// Where `dy` notches from `from` land: GTK's step of `page^(2/3)` a notch, kept in range.
fn wheel_target(from: f64, dy: f64, lower: f64, upper: f64, page: f64) -> f64 {
    (from + dy * page.powf(2.0 / 3.0))
        .min(upper - page)
        .max(lower)
}

/// Set `view`'s model while preserving scroll when its focused row disappears.
///
/// GTK otherwise moves focus to the first row after painting, scrolling lists to the top.
/// Handlers before and after `set_model`'s handler retain focus at the removed row's position
/// and cancel that fallback search.
pub(crate) fn set_model(view: &gtk::ListView, model: &impl IsA<gtk::SelectionModel>) {
    let (model, held) = (
        model.upcast_ref::<gtk::SelectionModel>(),
        Rc::new(Cell::new(false)),
    );
    let weak = view.downgrade();
    model.connect_items_changed({
        let (weak, held) = (weak.clone(), held.clone());
        move |_, _, removed, _| {
            held.set(removed > 0 && weak.upgrade().is_some_and(|view| has_focus(&view)));
        }
    });
    view.set_model(Some(model));
    model.connect_items_changed(move |_, _, _, _| {
        if held.take()
            && let Some(view) = weak.upgrade()
            && !has_focus(&view)
        {
            view.grab_focus();
        }
    });
}

/// Move focus before removing a focused row: next visible row, previous or `fallback`.
/// Avoid GTK's fallback to the window's first focusable widget and resulting scroll jump.
pub(crate) fn hand_on_focus(row: &gtk::ListBoxRow, fallback: &impl IsA<gtk::Widget>) {
    if !row.state_flags().contains(gtk::StateFlags::FOCUS_WITHIN) {
        return;
    }
    let shown =
        |w: &gtk::Widget| w.is::<gtk::ListBoxRow>() && w.is_child_visible() && w.is_sensitive();
    let beside = std::iter::successors(row.next_sibling(), |w| w.next_sibling())
        .find(shown)
        .or_else(|| std::iter::successors(row.prev_sibling(), |w| w.prev_sibling()).find(shown));
    if !beside.is_some_and(|w| w.grab_focus()) {
        fallback.grab_focus();
    }
}

/// Whether the keyboard focus is on one of `view`'s rows.
fn has_focus(view: &gtk::ListView) -> bool {
    view.root()
        .and_then(|root| root.focus())
        .is_some_and(|focus| focus.is_ancestor(view))
}

/// Typed row setup/binding for list factories, centralizing GObject/widget downcasts.
/// Pass the list item to setup for rows whose drawing uses the bound object.
pub(crate) fn factory<W: IsA<gtk::Widget>>(
    setup: impl Fn(&gtk::ListItem) -> W + 'static,
    bind: impl Fn(&W, &gtk::ListItem) + 'static,
) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(move |_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("list item");
        item.set_child(Some(&setup(item)));
    });
    factory.connect_bind(move |_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("list item");
        if let Some(row) = item.child().and_downcast::<W>() {
            bind(&row, item);
        }
    });
    factory
}

/// [`factory`] for the commonest row of all: one ellipsized label.
pub(crate) fn label_factory(
    ellipsize: pango::EllipsizeMode,
    bind: impl Fn(&gtk::Label, &gtk::ListItem) + 'static,
) -> gtk::SignalListItemFactory {
    factory(
        move |_| {
            gtk::Label::builder()
                .xalign(0.0)
                .ellipsize(ellipsize)
                .build()
        },
        bind,
    )
}

/// The text a `GtkStringList` row carries, which is what every plain-label list is a list of.
pub(crate) fn row_text(item: &gtk::ListItem) -> Option<String> {
    item.item()
        .and_downcast::<gtk::StringObject>()
        .map(|s| s.string().to_string())
}

/// The text selected in `widget`, as Ctrl+Shift+F asks the focus for it: an entry's (the
/// `GtkText` inside it), a text view's (an editor, a notebook cell, a diff), a label's (a table
/// cell of the preview or a notebook's output) or a terminal's. A hidden entry's, a password's,
/// is not offered.
pub(crate) fn selected_text(widget: &gtk::Widget) -> Option<String> {
    if let Some(label) = widget.downcast_ref::<gtk::Label>() {
        let (start, end) = label.selection_bounds()?;
        let text = label.text();
        return Some(
            text.chars()
                .skip(start as usize)
                .take((end - start) as usize)
                .collect(),
        );
    }
    if let Some(editable) = widget.dynamic_cast_ref::<gtk::Editable>() {
        if widget.is::<gtk::Text>() && !widget.property::<bool>("visibility") {
            return None;
        }
        let (start, end) = editable.selection_bounds()?;
        return Some(editable.chars(start, end).into());
    }
    if let Some(view) = widget.dynamic_cast_ref::<gtk::TextView>() {
        let buffer = view.buffer();
        let (start, end) = buffer.selection_bounds()?;
        return Some(buffer.text(&start, &end, false).into());
    }
    use vte4::TerminalExt;
    let terminal = widget.dynamic_cast_ref::<vte4::Terminal>()?;
    terminal.text_selected(vte4::Format::Text).map(Into::into)
}

/// What a selection searches for in the one-line Search box: its first line, if that is not
/// empty.
pub(crate) fn search_query(selected: &str) -> Option<String> {
    let first = selected.lines().next().unwrap_or_default();
    (!first.is_empty()).then(|| first.to_string())
}

/// What a selection searches for as a find bar opens over it: all of it, if it is one line and
/// not empty. Lines selected are a block to work on rather than a phrase to look for, and leave
/// the bar's query as it was.
pub(crate) fn find_query(selected: &str) -> Option<String> {
    (!selected.is_empty() && !selected.contains(['\n', '\r'])).then(|| selected.to_string())
}

/// Show a menu on `host` at `anchor` and return its popover for close notifications.
///
/// Unparent on an idle after `closed`: closing occurs inside the item's click, and removing
/// the parent sooner loses the host action group before dispatch. Restore prior focus on
/// close so document keys work again; actions may then move focus elsewhere.
pub(crate) fn popup_menu(
    host: &impl IsA<gtk::Widget>,
    menu: &gio::Menu,
    anchor: Option<gdk::Rectangle>,
) -> gtk::PopoverMenu {
    let popover = gtk::PopoverMenu::from_model(Some(menu));
    popover.set_parent(host);
    popover.set_has_arrow(false);
    popover.set_pointing_to(anchor.as_ref());
    let had = host.root().and_then(|r| r.focus()).map(|w| w.downgrade());
    popover.connect_closed(move |p| {
        if let Some(had) = had.as_ref().and_then(|w| w.upgrade()) {
            had.grab_focus();
        }
        let p = p.clone();
        glib::idle_add_local_once(move || p.unparent());
    });
    popover.popup();
    popover
}

/// Set or clear a style class so recycled rows never retain stale state.
pub(crate) fn set_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    match on {
        true => widget.add_css_class(class),
        false => widget.remove_css_class(class),
    }
}

/// Put `css` on the display in place of the provider `slot` holds, keeping the new one there, or
/// with `None` only take the old one off. Replaced rather than stacked: a rule written again on
/// every font or theme change would otherwise grow the display's provider list for good.
pub(crate) fn replace_display_css(slot: &RefCell<Option<gtk::CssProvider>>, css: Option<&str>) {
    let Some(display) = gdk::Display::default() else {
        return;
    };
    if let Some(old) = slot.take() {
        gtk::style_context_remove_provider_for_display(&display, &old);
    }
    let Some(css) = css else {
        return;
    };
    let provider = gtk::CssProvider::new();
    provider.load_from_string(css);
    gtk::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    slot.replace(Some(provider));
}

/// Claim overlaid button presses with its click gesture before release, preventing
/// the underlying text view from moving the caret or taking focus. Group the gestures
/// so the claim does not deny the button's own click.
pub(crate) fn claim_press(button: &gtk::Button) {
    let claim = gtk::GestureClick::new();
    claim.set_propagation_phase(gtk::PropagationPhase::Capture);
    claim.connect_pressed(|gesture, _, _, _| {
        gesture.set_state(gtk::EventSequenceState::Claimed);
    });
    button.add_controller(claim.clone());
    let controllers = button.observe_controllers();
    let own = (0..controllers.n_items())
        .filter_map(|i| controllers.item(i).and_downcast::<gtk::GestureClick>())
        .find(|gesture| *gesture != claim);
    if let Some(own) = own {
        claim.group_with(&own);
    }
    button.set_focus_on_click(false);
}

/// Mark button revealers for [`reveal_on_hover`] so unrelated revealers remain untouched.
const HOVER_ACTIONS: &str = "accent-hover-actions";

/// The marker class on a row whose buttons already follow its hover ([`reveal_on_hover`]).
const WATCHED: &str = "accent-hover-row";

/// A revealer for a row's hover buttons, which slide in from the side ([`reveal_on_hover`]).
pub(crate) fn hover_revealer() -> gtk::Revealer {
    let revealer = gtk::Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::SlideLeft)
        .build();
    revealer.add_css_class(HOVER_ACTIONS);
    revealer
}

/// Reveal row buttons for pointer hover or keyboard focus, reserving no width when hidden.
///
/// A [`hover_revealer`] slides full-opacity buttons while names use available space. Watch
/// row PRELIGHT and FOCUS_WITHIN so keyboard navigation reveals controls before Tab needs
/// them. Pointer-created focus retains buttons only while hovered; remember presses until
/// both focus and pointer leave. FOCUS_VISIBLE alone cannot distinguish these cases reliably.
pub(crate) fn reveal_on_hover(row: &impl IsA<gtk::Widget>) {
    let row = row.upcast_ref::<gtk::Widget>();
    // Once per row widget, which in a list is recycled and bound again and again. The class is
    // the marker, there being nowhere else to keep one bit on a widget GTK made for itself.
    if row.has_css_class(WATCHED) {
        return;
    }
    row.add_css_class(WATCHED);
    let clicked = Rc::new(Cell::new(false));
    let press = gtk::GestureClick::new();
    // Ahead of the row's own gesture and of any button's, which are what move the focus.
    press.set_propagation_phase(gtk::PropagationPhase::Capture);
    let mark = clicked.clone();
    press.connect_pressed(move |_, _, _, _| mark.set(true));
    row.add_controller(press);
    let update = Rc::new(move |row: &gtk::Widget| {
        let flags = row.state_flags();
        let hovered = flags.contains(gtk::StateFlags::PRELIGHT);
        let focused = flags.contains(gtk::StateFlags::FOCUS_WITHIN);
        let revealers = revealers(row);
        // An open menu keeps the button it hangs from on screen, or it would close under the
        // pointer that left the row for it; GTK does not count the menu's focus as the row's.
        let open = revealers.iter().flat_map(menus).any(|m| m.is_active());
        // Forget the press only once the focus stays away: GTK takes it off the row and puts it
        // back when it moves between the row and a button inside, and when a menu closes.
        if !hovered && !focused && !open {
            let (row, clicked) = (row.downgrade(), clicked.clone());
            glib::idle_add_local_once(move || {
                let away = gtk::StateFlags::PRELIGHT | gtk::StateFlags::FOCUS_WITHIN;
                if row
                    .upgrade()
                    .is_some_and(|row| !row.state_flags().intersects(away))
                {
                    clicked.set(false);
                }
            });
        }
        let on = hovered || (focused && !clicked.get()) || open;
        for revealer in revealers {
            revealer.set_reveal_child(on);
        }
    });
    // A menu closing changes no state on the row, the pointer having left it already.
    for menu in revealers(row).iter().flat_map(menus) {
        let (row, update) = (row.downgrade(), update.clone());
        menu.connect_active_notify(move |_| {
            if let Some(row) = row.upgrade() {
                update(&row);
            }
        });
    }
    row.connect_state_flags_changed(move |row, _| update(row));
}

/// The marker class on a list row that already opens a [`row_menu`].
const MENU_ROW: &str = "accent-menu-row";

/// Open a menu for a list row on a right-click, or on Menu or Shift+F10 while the row has the
/// keyboard. `build` gets the row's child and answers the menu and the widget it hangs from, whose
/// actions it resolves: a plain box, which GTK re-presents the menu from (States). Call it on the
/// GTK list row, once it is there (bound, as for [`reveal_on_hover`]); a recycled row keeps the
/// first `build`, which serves whatever it shows.
pub(crate) fn row_menu(
    row: &impl IsA<gtk::Widget>,
    build: impl Fn(&gtk::Widget) -> Option<(gtk::Widget, gio::Menu)> + 'static,
) {
    let row = row.upcast_ref::<gtk::Widget>();
    if row.has_css_class(MENU_ROW) {
        return;
    }
    row.add_css_class(MENU_ROW);
    let open = Rc::new(move |row: &gtk::Widget, at: Option<(f64, f64)>| {
        let Some((host, menu)) = row.first_child().and_then(|child| build(&child)) else {
            return;
        };
        // At the pointer, or under the whole row for the keyboard.
        let anchor = match at.and_then(|(x, y)| {
            row.compute_point(&host, &gtk::graphene::Point::new(x as f32, y as f32))
        }) {
            Some(p) => gdk::Rectangle::new(p.x() as i32, p.y() as i32, 1, 1),
            None => gdk::Rectangle::new(0, 0, host.width(), host.height()),
        };
        popup_menu(&host, &menu, Some(anchor));
    });
    let click = gtk::GestureClick::builder()
        .button(gdk::BUTTON_SECONDARY)
        .propagation_phase(gtk::PropagationPhase::Capture)
        .build();
    let on_click = open.clone();
    click.connect_pressed(move |gesture, _, x, y| {
        // Claimed, so the list neither activates nor selects on the right button.
        gesture.set_state(gtk::EventSequenceState::Claimed);
        if let Some(row) = gesture.widget() {
            on_click(&row, Some((x, y)));
        }
    });
    row.add_controller(click);
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(move |keys, key, _, state| {
        use gdk::ModifierType as M;
        let mods = state & (M::CONTROL_MASK | M::SHIFT_MASK | M::ALT_MASK | M::SUPER_MASK);
        let shift = mods == M::SHIFT_MASK;
        if key == gdk::Key::Menu || (key == gdk::Key::F10 && shift) {
            if let Some(row) = keys.widget() {
                open(&row, None);
            }
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    row.add_controller(keys);
}

/// The menu buttons under `revealer`.
fn menus(revealer: &gtk::Revealer) -> Vec<gtk::MenuButton> {
    let mut found = Vec::new();
    let mut todo = vec![revealer.clone().upcast::<gtk::Widget>()];
    while let Some(widget) = todo.pop() {
        if let Ok(menu) = widget.clone().downcast::<gtk::MenuButton>() {
            found.push(menu);
            continue;
        }
        let mut child = widget.first_child();
        while let Some(c) = child {
            child = c.next_sibling();
            todo.push(c);
        }
    }
    found
}

/// Every [`hover_revealer`] under `row` — in a list row, one per layout its stack can show.
fn revealers(row: &gtk::Widget) -> Vec<gtk::Revealer> {
    let mut found = Vec::new();
    let mut todo = vec![row.clone()];
    while let Some(widget) = todo.pop() {
        if widget.has_css_class(HOVER_ACTIONS)
            && let Ok(revealer) = widget.clone().downcast::<gtk::Revealer>()
        {
            found.push(revealer);
            continue;
        }
        let mut child = widget.first_child();
        while let Some(c) = child {
            child = c.next_sibling();
            todo.push(c);
        }
    }
    found
}

/// A flat icon button, centred in its row, named by its tooltip.
pub(crate) fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(tooltip)
        .valign(gtk::Align::Center)
        .build();
    button.add_css_class("flat");
    // The tooltip's words are its name for a screen reader too, an icon having none of its own.
    button.update_property(&[gtk::accessible::Property::Label(tooltip)]);
    button
}

/// How long a fade, a crossfade or a slide takes: GtkRevealer's own default, which the revealers
/// keep and the stacks, whose own is 200 ms, are set to (DESIGN.md, Motion).
pub(crate) const FADE_MS: u32 = 250;

/// [`fade_in`]'s easing as a stylesheet writes it: libadwaita's ease-out cubic, which GtkRevealer
/// and GtkStack ease with too.
pub(crate) const CSS_EASING: &str = "cubic-bezier(0.33, 1, 0.68, 1)";

/// Fade in over [`FADE_MS`] with libadwaita easing; finish immediately when animations
/// are disabled or unmapped. Retain the animation until completion to avoid partial opacity.
pub(crate) fn fade_in(widget: &impl IsA<gtk::Widget>) {
    let target = adw::PropertyAnimationTarget::new(widget.upcast_ref::<gtk::Widget>(), "opacity");
    let fade = adw::TimedAnimation::new(widget, 0.0, 1.0, FADE_MS, target);
    fade.set_easing(adw::Easing::EaseOutCubic);
    let kept = RefCell::new(Some(fade.clone()));
    fade.connect_done(move |_| drop(kept.take()));
    fade.play();
}

/// One fade of a widget's opacity, kept for a widget that comes and goes faster than it fades
/// (the cell buttons under a pointer sweeping a notebook): each change turns it round from where
/// it is, where [`fade_in`] would start one more animation per call. Faded out, it is hidden.
pub(crate) struct Fade {
    widget: gtk::Widget,
    animation: adw::TimedAnimation,
}

impl Fade {
    pub(crate) fn new(widget: &impl IsA<gtk::Widget>) -> Fade {
        let widget = widget.upcast_ref::<gtk::Widget>().clone();
        let target = adw::PropertyAnimationTarget::new(&widget, "opacity");
        let animation = adw::TimedAnimation::new(&widget, 0.0, 1.0, FADE_MS, target);
        animation.set_easing(adw::Easing::EaseOutCubic);
        let weak = widget.downgrade();
        animation.connect_done(move |animation| {
            if animation.value_to() == 0.0
                && let Some(widget) = weak.upgrade()
            {
                widget.set_visible(false);
            }
        });
        Fade { widget, animation }
    }

    /// Show the widget and fade it in from nothing.
    pub(crate) fn fade_in(&self) {
        self.play(0.0, 1.0);
    }

    /// Fade towards `opacity` from wherever the widget is, unless on its way there already.
    pub(crate) fn to(&self, opacity: f64) {
        let at = match self.widget.is_visible() {
            true => self.widget.opacity(),
            false => 0.0,
        };
        let heading = match self.animation.state() {
            adw::AnimationState::Playing => self.animation.value_to(),
            _ => at,
        };
        if heading != opacity {
            self.play(at, opacity);
        }
    }

    /// Stop wherever the fade is, the widget at `opacity` at once.
    pub(crate) fn set(&self, opacity: f64) {
        self.animation.pause();
        self.widget.set_opacity(opacity);
    }

    fn play(&self, from: f64, to: f64) {
        if to > 0.0 {
            self.widget.set_visible(true);
        }
        self.animation.set_value_from(from);
        self.animation.set_value_to(to);
        self.animation.play();
    }
}

/// The class on a tree expander, or on the Git pane's chevron, while its arrow turns
/// (`build::install_chrome_css`).
pub(crate) const TURNING: &str = "accent-turning";

/// Turn `expander`'s arrow as its row opens or closes, and only then: a list binds its row widgets
/// to other rows as it scrolls, and an arrow that turned whenever its widget was bound to a row
/// open where the last was closed would spin under the scroll. The arrow's transition is on while
/// the class is, held twice the turn, the transition starting at the next frame.
pub(crate) fn turn_arrows(expander: &gtk::TreeExpander) {
    let bound: RefCell<Option<(gtk::TreeListRow, glib::SignalHandlerId)>> = RefCell::default();
    let held: Rc<Cell<Option<glib::SourceId>>> = Rc::default();
    fn settle(expander: &gtk::TreeExpander, held: &Cell<Option<glib::SourceId>>) {
        if let Some(id) = held.take() {
            id.remove();
        }
        expander.remove_css_class(TURNING);
    }
    expander.connect_list_row_notify(move |expander| {
        if let Some((row, handler)) = bound.take() {
            row.disconnect(handler);
        }
        settle(expander, &held);
        let Some(row) = expander.list_row() else {
            return;
        };
        let (weak, held) = (expander.downgrade(), held.clone());
        let handler = row.connect_expanded_notify(move |_| {
            let Some(expander) = weak.upgrade() else {
                return;
            };
            settle(&expander, &held);
            expander.add_css_class(TURNING);
            let (weak, slot) = (expander.downgrade(), held.clone());
            let turn = Duration::from_millis(u64::from(2 * FADE_MS));
            held.set(Some(glib::timeout_add_local_once(turn, move || {
                slot.take();
                if let Some(expander) = weak.upgrade() {
                    expander.remove_css_class(TURNING);
                }
            })));
        });
        bound.replace(Some((row, handler)));
    });
}

/// Timed progress pulse because GTK4 has no indeterminate mode; cancel timers when work or its window ends.
pub(crate) struct Pulse {
    bar: gtk::ProgressBar,
    /// Shared with the timer's own closure, so it can clear the slot when it stops itself.
    id: Rc<Cell<Option<glib::SourceId>>>,
    /// The bar fading in on its first shown step, stopped by [`hide`](Self::hide).
    fade: Rc<Fade>,
}

impl Drop for Pulse {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Pulse {
    pub(crate) fn new(bar: &gtk::ProgressBar) -> Pulse {
        Pulse {
            bar: bar.clone(),
            id: Rc::new(Cell::new(None)),
            fade: Rc::new(Fade::new(bar)),
        }
    }

    /// Pulse every `every`, fading the bar in after `after` steps to suppress brief waits.
    ///
    /// Use opacity to preserve layout. An active pulse is not restarted, so repeated messages
    /// cannot keep it permanently at the start of its cycle.
    pub(crate) fn start(&self, every: Duration, after: u32) {
        if self.running() {
            return;
        }
        let (bar, slot, fade) = (self.bar.clone(), self.id.clone(), self.fade.clone());
        let mut steps = 0;
        self.id.set(Some(glib::timeout_add_local(every, move || {
            // The owner can outlive its window — a query still on a worker thread holds the search
            // pane's — so `Drop` may come late. An unrooted bar means the window closed under the
            // work; that is the timer's cue to stop on its own.
            if bar.root().is_none() {
                slot.set(None);
                return glib::ControlFlow::Break;
            }
            steps += 1;
            if steps >= after {
                fade.to(1.0);
                bar.pulse();
            }
            glib::ControlFlow::Continue
        })));
    }

    /// Stop pulsing, the bar left as it is: for a step that measures itself.
    pub(crate) fn stop(&self) {
        if let Some(id) = self.id.take() {
            id.remove();
        }
    }

    /// Fade the bar in, unless it is in or on its way.
    pub(crate) fn show(&self) {
        self.fade.to(1.0);
    }

    /// The wait is over: no pulse, and the bar gone at once, a fade still running stopped
    /// rather than left to bring it back.
    pub(crate) fn hide(&self) {
        self.stop();
        self.fade.set(0.0);
    }

    pub(crate) fn running(&self) -> bool {
        let id = self.id.take();
        let running = id.is_some();
        self.id.set(id);
        running
    }
}

/// Debounce repeated requests into one pending call after activity settles.
pub(crate) struct Debounce {
    delay: Duration,
    pending: Rc<RefCell<Option<glib::SourceId>>>,
}

impl Drop for Debounce {
    /// Cancel pending timeouts when the pane drops so they cannot access a closed window.
    fn drop(&mut self) {
        self.cancel();
    }
}

impl Debounce {
    pub(crate) fn new(delay: Duration) -> Debounce {
        Debounce {
            delay,
            pending: Rc::new(RefCell::new(None)),
        }
    }

    /// Run `f` once the delay has passed with nothing else asked for.
    pub(crate) fn call(&self, f: impl FnOnce() + 'static) {
        self.cancel();
        let pending = self.pending.clone();
        let id = glib::timeout_add_local_once(self.delay, move || {
            *pending.borrow_mut() = None;
            f();
        });
        *self.pending.borrow_mut() = Some(id);
    }

    /// Run `f` after the delay unless already pending, preserving the first request.
    ///
    /// Unlike [`call`](Self::call), this prevents repeated requests from postponing state-based
    /// work such as session saving indefinitely.
    pub(crate) fn call_once(&self, f: impl FnOnce() + 'static) {
        if self.pending.borrow().is_none() {
            self.call(f);
        }
    }

    /// Drop whatever is pending, for the keystroke that is answered on the spot instead.
    pub(crate) fn cancel(&self) {
        if let Some(id) = self.pending.borrow_mut().take() {
            id.remove();
        }
    }
}

/// Hear `view`'s vertical adjustment, or its horizontal one, through `connect`, which connects
/// to the adjustment it is given and returns the handlers: again for each adjustment the view is
/// given, the last one let go of. A comparison puts a column on the adjustment the columns share
/// and gives it its own back when it goes, so a handler connected once goes deaf meanwhile.
pub(crate) fn follow_adjustment(
    view: &impl IsA<gtk::Scrollable>,
    vertical: bool,
    connect: impl Fn(&gtk::Adjustment) -> Vec<glib::SignalHandlerId> + 'static,
) {
    let heard = RefCell::new(None::<(gtk::Adjustment, Vec<glib::SignalHandlerId>)>);
    let hear = move |view: &gtk::Scrollable| {
        if let Some((adjustment, ids)) = heard.take() {
            ids.into_iter().for_each(|id| adjustment.disconnect(id));
        }
        let adjustment = match vertical {
            true => view.vadjustment(),
            false => view.hadjustment(),
        };
        if let Some(adjustment) = adjustment {
            let ids = connect(&adjustment);
            heard.replace(Some((adjustment, ids)));
        }
    };
    let view = view.upcast_ref::<gtk::Scrollable>();
    hear(view);
    let property = match vertical {
        true => "vadjustment",
        false => "hadjustment",
    };
    view.connect_notify_local(Some(property), move |view, _| hear(view));
}

/// A tab callback slot with signature `F`, usually `dyn Fn(&Rc<Tab>)`.
///
/// Clone the handler before invoking it ([`Hook::get`]) so callbacks can re-enter and update
/// hooks without borrowing the cell recursively.
pub(crate) struct Hook<F: ?Sized>(RefCell<Option<Rc<F>>>);

impl<F: ?Sized> Default for Hook<F> {
    fn default() -> Self {
        Hook(RefCell::new(None))
    }
}

impl<F: ?Sized> Hook<F> {
    pub(crate) fn set(&self, f: Rc<F>) {
        *self.0.borrow_mut() = Some(f);
    }

    /// The handler, to call once the cell is let go of.
    pub(crate) fn get(&self) -> Option<Rc<F>> {
        self.0.borrow().clone()
    }
}

impl<T> Hook<dyn Fn(&Rc<T>)> {
    /// Call the handler, if one is set, with the tab it is about.
    pub(crate) fn emit(&self, on: &Rc<T>) {
        if let Some(f) = self.get() {
            f(on);
        }
    }
}

/// A cursor `size` pixels square from its RGBA `pixels`, row by row, its hotspot in the middle.
pub(crate) fn cursor_from(size: i32, pixels: Vec<u8>) -> gdk::Cursor {
    let texture = gdk::MemoryTexture::new(
        size,
        size,
        gdk::MemoryFormat::R8g8b8a8,
        &glib::Bytes::from_owned(pixels),
        size as usize * 4,
    );
    gdk::Cursor::from_texture(&texture, size / 2, size / 2, None)
}

/// How far the press `controller` is handling may travel and still be a click: 3 px with a mouse
/// or a touchpad, and GTK's drag threshold, 8 px unless set otherwise, with a finger or a pen,
/// which wobble as they touch down (user decision 2026-11-19).
pub(crate) fn click_slop(controller: &impl IsA<gtk::EventController>) -> f64 {
    // A pen by its tool, since Wayland gives a tablet as a logical mouse.
    let pen = controller.current_event().and_then(|e| e.device_tool());
    let source = controller.current_event_device().map(|d| d.source());
    let widget = controller.widget();
    let threshold = widget.map_or(8, |w| w.settings().gtk_dnd_drag_threshold());
    slop(pen.is_some(), source, threshold)
}

/// [`click_slop`] for a press by a pen's tool (`pen`) or else a device of `source`, GTK's drag
/// threshold being `threshold`.
fn slop(pen: bool, source: Option<gdk::InputSource>, threshold: i32) -> f64 {
    use gdk::InputSource::{Pen, Touchscreen};
    match (pen, source) {
        (true, _) | (_, Some(Pen | Touchscreen)) => f64::from(threshold),
        _ => 3.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finger_or_a_pen_may_travel_further_in_a_click() {
        use gdk::InputSource::{Mouse, Pen, Touchpad, Touchscreen};
        assert_eq!(slop(false, Some(Mouse), 8), 3.0);
        assert_eq!(slop(false, Some(Touchpad), 8), 3.0);
        assert_eq!(slop(false, Some(Touchscreen), 8), 8.0);
        assert_eq!(slop(false, Some(Pen), 8), 8.0);
        // A tablet Wayland gives as a mouse, and GTK's threshold as set.
        assert_eq!(slop(true, Some(Mouse), 12), 12.0);
    }

    #[test]
    fn a_wheel_notch_lands_a_step_on_and_stays_in_range() {
        // A 1000 px page steps 100 px a notch, as GTK's does.
        assert!((wheel_target(0.0, 1.0, 0.0, 5000.0, 1000.0) - 100.0).abs() < 1e-9);
        assert_eq!(wheel_target(3950.0, 1.0, 0.0, 5000.0, 1000.0), 4000.0);
        assert_eq!(wheel_target(50.0, -1.0, 0.0, 5000.0, 1000.0), 0.0);
        // Shorter than its page: nowhere to go.
        assert_eq!(wheel_target(0.0, 1.0, 0.0, 500.0, 1000.0), 0.0);
    }

    #[test]
    fn a_selection_searches_for_its_first_line() {
        assert_eq!(
            search_query("alpha beta\ngamma").as_deref(),
            Some("alpha beta")
        );
        assert_eq!(search_query("alpha\r\n").as_deref(), Some("alpha"));
        assert_eq!(search_query("\nalpha"), None);
        assert_eq!(search_query(""), None);
    }
}

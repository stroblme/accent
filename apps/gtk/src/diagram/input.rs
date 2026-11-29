//! Diagram context menus, action keys and page-turning scroll overshoot.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use accent_drawio::CellId;
use adw::prelude::*;
use gtk::{gdk, gio, glib};

use super::geometry::{Overshoot, REST_MS, Sheet};
use super::props::Clip;
use super::{DiagramTab, Tool};

/// Whether Clear Waypoints has anything to do for `ids`, as draw.io enables it (`ss.connections`):
/// they are arrows alone, or one has waypoints, or an arrow is on one of them.
pub(super) fn clears_waypoints(sheet: &Sheet, ids: &[CellId]) -> bool {
    let on = |end: &Option<CellId>| end.as_ref().is_some_and(|e| ids.contains(e));
    ids.iter().all(|id| sheet.is_edge(id))
        || ids.iter().any(|id| !sheet.waypoints(id).is_empty())
        || (sheet.page.cells.iter()).any(|c| c.edge && (on(&c.source) || on(&c.target)))
}

impl DiagramTab {
    /// Select the right-clicked cell unless already selected, or clear selection on
    /// empty space, matching draw.io's `mxPopupMenuHandler`.
    pub(super) fn wire_menu(self: &Rc<Self>) {
        let secondary = gtk::GestureClick::builder()
            .button(gdk::BUTTON_SECONDARY)
            .build();
        secondary.connect_pressed(glib::clone!(
            #[weak(rename_to = tab)]
            self,
            // Every entry edits, and a presented page is read only. The press gives the canvas
            // the keyboard, as any press on a PDF page does, so the keys act on what the menu did.
            move |_, _, x, y| {
                tab.view.grab_focus();
                if tab.presenting.get().is_none() {
                    tab.menu_at(x, y);
                }
            }
        ));
        self.view.add_controller(secondary);
    }

    /// The menu under the pointer, at widget `(x, y)`: the clipboard and Duplicate and Delete,
    /// Copy Position and Copy Size for one shape and Copy Style for one cell, Group or Ungroup
    /// and the arrow commands ([`Self::arrow_items`]) where they apply, the order with
    /// Bring Forward and Send Backward for one cell, and Edit Label for one cell; over nothing
    /// selected, Paste alone. The one paste offered is for what the
    /// clipboard holds: Paste Position or Paste Size for a position or a size, onto the shapes
    /// that take one, Paste Style for a style, and Paste for anything else. Window actions, so
    /// the palette lists them and they can be rebound.
    fn menu_at(self: &Rc<Self>, x: f64, y: f64) {
        match self.view.cell_at(x, y) {
            Some(cell) if !self.selection.borrow().contains(&cell) => self.select(vec![cell]),
            Some(_) => {}
            None => self.select(Vec::new()),
        }
        let ids = self.selection();
        let held = Clip::held(&self.view.clipboard());
        let menu = gio::Menu::new();
        let section = |actions: &[&str]| {
            let part = gio::Menu::new();
            for action in actions {
                part.append(Some(crate::actions::label_of(action)), Some(action));
            }
            if part.n_items() > 0 {
                menu.append_section(None, &part);
            }
        };
        if ids.is_empty() {
            if held.is_none() {
                section(&["win.diagram-paste"]);
            }
        } else {
            let mut clipboard = vec!["win.diagram-cut", "win.diagram-copy"];
            if held.is_none() {
                clipboard.push("win.diagram-paste");
            }
            clipboard.extend(["win.diagram-duplicate", "win.diagram-delete"]);
            section(&clipboard);
            let (groups, shape) = {
                let editor = self.editor.borrow();
                let page = editor.page(self.page_index.get());
                let group =
                    |id: &CellId| page.as_ref().is_ok_and(|p| p.children(id).next().is_some());
                // The one shape whose place and size Position and Size show.
                let shape = match ids.as_slice() {
                    [id] => (page.as_ref().ok().and_then(|p| p.cell(id))).is_some_and(|c| {
                        c.vertex && c.geometry.as_ref().is_some_and(|g| !g.relative)
                    }),
                    _ => false,
                };
                (ids.iter().any(group), shape)
            };
            let mut looks = Vec::new();
            let placeable = || !self.placeable(&ids).is_empty();
            for (clip, copy, paste) in [
                (
                    Clip::Position,
                    "win.diagram-copy-position",
                    "win.diagram-paste-position",
                ),
                (
                    Clip::Size,
                    "win.diagram-copy-size",
                    "win.diagram-paste-size",
                ),
            ] {
                if shape {
                    looks.push(copy);
                }
                if held == Some(clip) && placeable() {
                    looks.push(paste);
                }
            }
            if ids.len() == 1 {
                looks.push("win.diagram-copy-style");
            }
            if held == Some(Clip::Style) {
                looks.push("win.diagram-paste-style");
            }
            section(&looks);
            let mut grouping = Vec::new();
            if ids.len() > 1 {
                grouping.push("win.diagram-group");
            }
            if groups {
                grouping.push("win.diagram-ungroup");
            }
            section(&grouping);
            self.arrow_items(&menu, &ids, x, y);
            // Forward and Backward for one cell, as draw.io's menu has them
            // (`Menus.addPopupMenuArrangeItems`).
            let mut order = vec!["win.diagram-to-front", "win.diagram-to-back"];
            if ids.len() == 1 {
                order.extend(["win.diagram-forward", "win.diagram-backward"]);
            }
            section(&order);
            if ids.len() == 1 {
                section(&["win.diagram-edit-label"]);
            }
        }
        // Over nothing selected with a position, a size or a style held, there is nothing to offer.
        if menu.n_items() == 0 {
            return;
        }
        // Parented to the tab's box, not the canvas, which allocates itself: a popover on it
        // would never be presented again (DESIGN.md, States).
        let Some(host) = self.overlay.parent().and_downcast::<gtk::Box>() else {
            return;
        };
        let at = gtk::graphene::Point::new(x as f32, y as f32);
        let at = self.view.compute_point(&host, &at).unwrap_or(at);
        let anchor = gdk::Rectangle::new(at.x() as i32, at.y() as i32, 1, 1);
        crate::widgets::popup_menu(&host, &menu, Some(anchor));
    }

    /// The arrow commands of the menu at widget `(x, y)` over `ids`, as draw.io's (Menus.js
    /// 1739-1797): Reverse Arrow over arrows alone; for one arrow that bends, Remove Waypoint over
    /// one of its waypoints and Add Waypoint anywhere else, where the menu opened, from a group of
    /// the tab's own since only the menu has a point to act at; and Clear Waypoints where it has
    /// anything to take off ([`clears_waypoints`]).
    fn arrow_items(self: &Rc<Self>, menu: &gio::Menu, ids: &[CellId], x: f64, y: f64) {
        let Some(sheet) = self.view.sheet() else {
            return;
        };
        let part = gio::Menu::new();
        if ids.iter().all(|id| sheet.is_edge(id)) {
            let reverse = "win.diagram-reverse";
            part.append(Some(crate::actions::label_of(reverse)), Some(reverse));
        }
        let bends = |id: &CellId| {
            let style = sheet.page.cell(id).map(|c| c.style.resolve(true));
            let bendable = sheet.edge_kind(id).is_some() && !sheet.is_pinned(id);
            bendable && style.is_some_and(|s| accent_drawio::handle::takes_waypoints(&s))
        };
        if let [id] = ids
            && bends(id)
            && let Some(host) = self.overlay.parent()
        {
            let (label, edit) = match self.view.removed_waypoint(x, y, true) {
                Some(edit) => ("Remove Waypoint", Some(edit)),
                None => ("Add Waypoint", self.view.added_waypoint(id, x, y)),
            };
            if let Some(edit) = edit {
                let action = gio::SimpleAction::new("waypoint", None);
                action.connect_activate(glib::clone!(
                    #[weak(rename_to = tab)]
                    self,
                    move |_, _| tab.apply(edit.clone())
                ));
                let group = gio::SimpleActionGroup::new();
                group.add_action(&action);
                host.insert_action_group("canvas", Some(&group));
                part.append(Some(label), Some("canvas.waypoint"));
            }
        }
        if clears_waypoints(&sheet, ids) {
            let clear = "win.diagram-clear-waypoints";
            part.append(Some(crate::actions::label_of(clear)), Some(clear));
        }
        if part.n_items() > 0 {
            menu.append_section(None, &part);
        }
    }

    /// Route canvas keys to window actions. Undo, Select All and Delete are local
    /// handlers so they act on the focused widget rather than global accelerators.
    pub(super) fn wire_keys(self: &Rc<Self>) {
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = tab)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, state| {
                let ctrl = state.contains(crate::platform::PRIMARY_MODIFIER);
                if !ctrl
                    && state.intersects(
                        gdk::ModifierType::CONTROL_MASK
                            | gdk::ModifierType::META_MASK
                            | gdk::ModifierType::SUPER_MASK,
                    )
                {
                    return glib::Propagation::Proceed;
                }
                let alt = state.contains(gdk::ModifierType::ALT_MASK);
                let shift = state.contains(gdk::ModifierType::SHIFT_MASK);
                let step = if shift { 10.0 } else { 1.0 };
                let presenting = tab.presenting.get().is_some();
                match key {
                    // A presented page is a slide, which Space, the arrows and the paging keys
                    // read on through, as they do a presented PDF, and nothing edits: a chord goes
                    // on to the window, and any other key that reaches the canvas does nothing,
                    // an arrow included, which would move the keyboard off the page.
                    gdk::Key::space if presenting && shift => tab.run("win.diagram-previous-page"),
                    gdk::Key::space | gdk::Key::Right | gdk::Key::Page_Down
                        if presenting && !ctrl =>
                    {
                        tab.run("win.diagram-next-page")
                    }
                    gdk::Key::Left | gdk::Key::Page_Up if presenting && !ctrl => {
                        tab.run("win.diagram-previous-page")
                    }
                    // `n`, `p`, `Home` and `End` read a presented PDF, and a presented diagram so.
                    gdk::Key::n if presenting && !ctrl => tab.run("win.diagram-next-page"),
                    gdk::Key::p if presenting && !ctrl => tab.run("win.diagram-previous-page"),
                    gdk::Key::Home if presenting && !ctrl => tab.show_page(0),
                    gdk::Key::End if presenting && !ctrl => {
                        tab.show_page(tab.page_count().saturating_sub(1))
                    }
                    _ if presenting && (ctrl || alt) => return glib::Propagation::Proceed,
                    _ if presenting => {}
                    gdk::Key::z | gdk::Key::Z if ctrl && shift => tab.run("win.diagram-redo"),
                    gdk::Key::z if ctrl => tab.run("win.diagram-undo"),
                    gdk::Key::y if ctrl => tab.run("win.diagram-redo"),
                    gdk::Key::a if ctrl => tab.run("win.diagram-select-all"),
                    gdk::Key::c if ctrl => tab.run("win.diagram-copy"),
                    gdk::Key::x if ctrl => tab.run("win.diagram-cut"),
                    gdk::Key::v if ctrl => tab.run("win.diagram-paste"),
                    gdk::Key::Delete | gdk::Key::BackSpace if ctrl => {
                        tab.run("win.diagram-delete-all")
                    }
                    gdk::Key::Delete | gdk::Key::BackSpace => tab.run("win.diagram-delete"),
                    gdk::Key::Return | gdk::Key::KP_Enter if !ctrl => {
                        tab.run("win.diagram-edit-label")
                    }
                    gdk::Key::Page_Down if !ctrl => tab.run("win.diagram-next-page"),
                    gdk::Key::Page_Up if !ctrl => tab.run("win.diagram-previous-page"),
                    gdk::Key::Left if !ctrl => tab.nudge(-step, 0.0),
                    gdk::Key::Right if !ctrl => tab.nudge(step, 0.0),
                    gdk::Key::Up if !ctrl => tab.nudge(0.0, -step),
                    gdk::Key::Down if !ctrl => tab.nudge(0.0, step),
                    gdk::Key::space if !ctrl => tab.view.set_panning(true),
                    gdk::Key::Escape if tab.ring.close_colours() => {}
                    gdk::Key::Escape if tab.tool.get() != Tool::Select => {
                        tab.run("win.diagram-select")
                    }
                    gdk::Key::Escape if tab.has_selection() => tab.select(Vec::new()),
                    _ if !ctrl && !alt && tab.type_into_label(key.to_unicode()) => {}
                    _ => return glib::Propagation::Proceed,
                }
                glib::Propagation::Stop
            }
        ));
        keys.connect_key_released(glib::clone!(
            #[weak(rename_to = tab)]
            self,
            move |_, key, _, _| {
                if key == gdk::Key::space {
                    tab.view.set_panning(false);
                }
            }
        ));
        self.view.add_controller(keys);
        // A key held while the canvas lost the keyboard never comes up here.
        let focus = gtk::EventControllerFocus::new();
        focus.connect_leave(glib::clone!(
            #[weak(rename_to = tab)]
            self,
            move |_| tab.view.set_panning(false)
        ));
        self.view.add_controller(focus);
    }

    /// A plain wheel pushed on past the top or bottom of the page turns it ([`Overshoot`]): a
    /// page being edited is pulled off its edge first, and springs back once the push rests for
    /// [`REST_MS`], the push still counting a while longer. Alt+wheel pages instead, a notch a
    /// page. Ahead of the scrolled window, which scrolls whatever this passes on.
    pub(super) fn wire_wheel(self: &Rc<Self>) {
        let overshoot = Rc::new(Cell::new(Overshoot::default()));
        let resting: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
        // What Alt+wheel has scrolled short of a notch (`zoom::wheel_steps`).
        let alt = Rc::new(Cell::new(0.0));
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        wheel.connect_scroll(glib::clone!(
            #[weak(rename_to = tab)]
            self,
            #[strong]
            overshoot,
            #[strong]
            resting,
            #[strong]
            alt,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |wheel, dx, dy| {
                // Ctrl zooms (`zoom::zoom_on_wheel`), Shift and a sideways swipe scroll across,
                // and Alt pages.
                let held = crate::platform::PRIMARY_MODIFIER | gdk::ModifierType::SHIFT_MASK;
                let state = wheel.current_event_state();
                if state.intersects(held) || dx.abs() >= dy.abs() {
                    return glib::Propagation::Proceed;
                }
                // Straight onto the next or previous page's top at the zoom it is at, or fitted
                // while presented, with no push at the edge of the one it leaves.
                if state.contains(gdk::ModifierType::ALT_MASK) {
                    let steps = crate::zoom::wheel_steps(&alt, dy, wheel.unit());
                    let land = tab.presenting.get().is_none().then_some(true);
                    for _ in 0..steps.unsigned_abs() {
                        if let Some(next) = tab.next_page(steps > 0) {
                            tab.show_page_landing(next, land);
                        }
                    }
                    if steps != 0 {
                        overshoot.set(Overshoot::default());
                        tab.view.set_pull(0.0);
                    }
                    return glib::Propagation::Stop;
                }
                alt.set(0.0);
                let room = tab.view.has_room(dy > 0.0);
                let ahead = tab.next_page(dy > 0.0).is_some();
                let swipe = wheel.unit() == gdk::ScrollUnit::Surface;
                // A presented page is a slide, turned by a notch as a presented PDF's is.
                let spring = tab.presenting.get().is_none();
                let mut push = overshoot.get();
                let turn = push.scroll(dy, room, swipe, spring, wheel.current_event_time());
                overshoot.set(push);
                match turn {
                    Some(forward) => {
                        tab.view.set_pull(0.0);
                        tab.turn_page(forward);
                    }
                    // Pulled only towards a page to turn to, and let go at once by a scroll.
                    None if spring => tab.view.set_pull(match ahead {
                        true => push.pull(swipe),
                        false => 0.0,
                    }),
                    None => {}
                }
                if spring {
                    tab.rest_after(&resting);
                }
                // At the edge only the margin is left for the scrolled window to scroll, and a
                // swipe it saw begin would be its own to the end (its `smooth_scroll`), never
                // reaching here again: the push is kept while there is a page to turn to.
                match room || !ahead {
                    true => glib::Propagation::Proceed,
                    false => glib::Propagation::Stop,
                }
            }
        ));
        // The fingers left the touchpad: the page springs back, and the next swipe may turn it.
        wheel.connect_scroll_end(glib::clone!(
            #[weak(rename_to = tab)]
            self,
            move |_| {
                overshoot.set(Overshoot::default());
                alt.set(0.0);
                if let Some(rest) = resting.take() {
                    rest.remove();
                }
                tab.view.release_pull();
            }
        ));
        self.view.add_controller(wheel);
    }

    /// Spring the page back once the push has rested for [`REST_MS`], each scroll putting that
    /// off. The push itself is remembered longer ([`Overshoot::scroll`]).
    fn rest_after(self: &Rc<Self>, resting: &Rc<RefCell<Option<glib::SourceId>>>) {
        if let Some(rest) = resting.take() {
            rest.remove();
        }
        let (tab, kept) = (Rc::downgrade(self), resting.clone());
        let rest = glib::timeout_add_local_once(Duration::from_millis(REST_MS), move || {
            // Gone by now, so never removed again.
            kept.take();
            if let Some(tab) = tab.upgrade() {
                tab.view.release_pull();
            }
        });
        resting.replace(Some(rest));
    }

    /// Fire a window action from the canvas's own keys (the PDF tab's `run`).
    fn run(&self, action: &str) {
        let _ = self.view.activate_action(action, None);
    }
}

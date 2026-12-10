//! Wiring a built window: the signal handlers on a pane's tab view, the window itself and the
//! file tree.

use super::*;
use crate::save::SavesModel;

/// Everything one pane's tab view has to answer for. Called for the pane the window is built with
/// and for every pane a split adds, so a new pane behaves exactly like the first one.
pub fn wire_pane(app: &Rc<App>, pane: &Rc<Pane>) {
    // While a note is presented, or its preview tab is in front, there is no editor on screen, so
    // find and go to line address the rendered preview instead. Closures rather than a
    // back-reference, so `find.rs` never sees `App`, and each of them answers for *this* pane:
    // the other pane's PDF must not decide whether this bar counts in pages.
    pane.find.wire(find::Wiring {
        presenting: Box::new(glib::clone!(
            #[weak]
            app,
            #[weak]
            pane,
            #[upgrade_or]
            false,
            // A PDF and a notebook answer find and go-to themselves, whether or not anything is
            // being presented, a diagram go-to, and the graph find.
            move || {
                app.presents_rendered(&pane)
                    || app.rendered_in(&pane).is_some()
                    || app.pdf_of(&pane).is_some()
                    || app.notebook_of(&pane).is_some()
                    || app.diagram_of(&pane).is_some()
                    || app.graph_of(&pane).is_some()
            }
        )),
        notebook: Box::new(glib::clone!(
            #[weak]
            app,
            #[weak]
            pane,
            #[upgrade_or]
            None,
            move || app.notebook_of(&pane).map(|nb| nb.rewritable())
        )),
        selected: Box::new(glib::clone!(
            #[weak]
            app,
            #[weak]
            pane,
            #[upgrade_or]
            None,
            move || app.notebook_of(&pane)?.selected_query()
        )),
        preview: Box::new(glib::clone!(
            #[weak]
            app,
            #[weak]
            pane,
            move |op| app.preview_find(&pane, op)
        )),
        pages: Box::new(glib::clone!(
            #[weak]
            app,
            #[weak]
            pane,
            #[upgrade_or]
            None,
            move || {
                app.pdf_of(&pane)
                    .map(|pdf| pdf.page_count())
                    .or_else(|| app.diagram_of(&pane).map(|d| d.page_count()))
                    .or_else(|| app.notebook_of(&pane).map(|nb| nb.cell_count()))
            }
        )),
        pdf: Box::new(glib::clone!(
            #[weak]
            app,
            #[weak]
            pane,
            #[upgrade_or]
            false,
            move || app.pdf_of(&pane).is_some()
        )),
        ranked: Box::new(glib::clone!(
            #[weak]
            app,
            #[weak]
            pane,
            #[upgrade_or]
            false,
            move || app.graph_of(&pane).is_some()
        )),
        mark: Box::new(glib::clone!(
            #[weak]
            app,
            #[weak]
            pane,
            move || {
                if let Some(here) = app.here(&pane) {
                    app.record(here);
                }
            }
        )),
        keyboard: Box::new(glib::clone!(
            #[weak]
            app,
            #[weak]
            pane,
            #[upgrade_or]
            None,
            move || keyboard_of(&app, &pane)
        )),
    });
    // A tab may only go once its buffer is on disk. When the save fails the close stops here and
    // `AdwTabView` waits for `close_page_finish`, which the dialog calls with the user's answer.
    pane.tabs.connect_close_page(glib::clone!(
        #[weak]
        app,
        #[weak]
        pane,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |tabs, page| {
            let dirty = app
                .open_tabs()
                .into_iter()
                .find(|t| &t.page == page)
                .filter(|t| t.save.modified.get());
            if let Some(tab) = dirty
                && let Err(e) = app.flush_tab(&tab)
            {
                let (tabs, page) = (tabs.clone(), page.clone());
                app.ask_unsaved(&tab, &e, move |app, close| {
                    if close {
                        // Only once the answer is in: a cancelled close must not have moved the
                        // selection off the tab it kept.
                        app.select_survivor(&page);
                        app.forget_page(&page);
                    }
                    tabs.close_page_finish(&page, close);
                });
                return glib::Propagation::Stop;
            }
            // A diagram and a notebook are the same, through their own save.
            let asks = match app.doc_for_page(page) {
                Some(Doc::Diagram(diagram)) => closing_asks(&app, tabs, page, &diagram),
                Some(Doc::Notebook(notebook)) => closing_asks(&app, tabs, page, &notebook),
                _ => false,
            };
            if asks {
                return glib::Propagation::Stop;
            }
            // A terminal editor still running in a kept tab is asked about: its unsaved changes
            // are beyond accent's reach.
            if let Some(term) = app.editor_asks(page) {
                let (tabs, page) = (tabs.clone(), page.clone());
                app.ask_close_editor(&term, move |app, close| {
                    if close {
                        app.select_survivor(&page);
                        app.forget_page(&page);
                    }
                    tabs.close_page_finish(&page, close);
                });
                return glib::Propagation::Stop;
            }
            app.select_survivor(page);
            app.forget_page(page);
            // The pane goes with its last tab.
            if tabs.n_pages() == 1 {
                app.hand_on_keyboard(&pane);
            }
            glib::Propagation::Proceed
        }
    ));
    // `setup-menu` fires with the page just before the popup and with `None` from an idle after
    // it hides. A model button activates its action before the popdown, so the page is still here
    // when the action runs, and afterwards `menu_rel` falls back to the active tab.
    pane.tabs.connect_setup_menu(glib::clone!(
        #[weak]
        app,
        move |tabs, page| {
            *app.menu_page.borrow_mut() = page.cloned();
            // The tab menu's items act on this page, and the hide gives them back to the tab in
            // front.
            app.sync_applicable();
            // Filled for the page that is about to show it: a `GtkPopoverMenu` follows the model
            // it was built from, so this is what puts a vault file's menu on its tab and on no
            // other. One model per pane, which is the one asked for here.
            if let Some(menu) = tabs.menu_model().and_downcast::<gio::Menu>() {
                let doc = page.and_then(|page| app.doc_for_page(page));
                let tab = actions::TabMenu {
                    movable: doc.as_ref().is_some_and(|doc| shell::movable(&app, doc)),
                    pinned: page.is_some_and(|page| app.is_pinned(page)),
                    view: match &doc {
                        Some(doc) if open::has_text_form(doc) => Some("win.open-as-text"),
                        Some(Doc::Terminal(t)) if t.edits().is_some() => Some("win.open-in-accent"),
                        Some(Doc::Diff(d)) if d.changes_shown().is_some() => {
                            Some("win.diff-show-changes")
                        }
                        _ => None,
                    },
                    file: tab_file(&app, doc),
                };
                actions::fill_tab_menu(&menu, &tab);
            }
        }
    ));
    pane.tabs.connect_selected_page_notify(glib::clone!(
        #[weak]
        app,
        #[weak]
        pane,
        move |tabs| {
            if let Some(page) = tabs.selected_page() {
                // A tab picked in the pane the reader is in fades in. Not one put back by a
                // restore or landing in another pane.
                let active = Rc::ptr_eq(&app.pane(), &pane);
                if active && !app.restoring() {
                    crate::widgets::fade_in(&page.child());
                }
                // The tab being left is still the front of the pane's MRU order until `touch`
                // runs, and it still holds its caret, so this is where the reader was: in the
                // active pane, with the keyboard there or outside every pane. A tab picked in
                // another pane is reached by its pane becoming the active one, which records the
                // place left (`App::set_active_pane`), and a file Back opens again is the step
                // itself.
                let reader = active && app.keyboard_pane().is_none_or(|k| Rc::ptr_eq(&k, &pane));
                if !app.reopened(&page)
                    && reader
                    && let Some(left) = pane.recent().first().filter(|p| **p != page)
                {
                    app.mark_page(left);
                }
                pane.touch(&page);
                // A page with no document yet is still being opened, and was selected by being
                // the first one added; any other is a tab someone picked.
                if app.doc_for_page(&page).is_some() {
                    app.reader_in(&pane);
                }
            }
            // This pane's bar, whether or not this pane has the keyboard: a tab dragged out of a
            // background pane must not leave that pane's bar holding a tab it no longer has.
            app.retarget_find(&pane);
            // A tab come to the front of a pane the keyboard is not in — the note in front of
            // it deleted by a sync — leaves the reader where they are typing, or Close Tab, the
            // title and the find bar would go over there with them still here.
            if app.keyboard_pane().is_none_or(|k| Rc::ptr_eq(&k, &pane)) {
                app.set_active_pane(&pane);
            }
            app.pdf_fronted(&pane);
            app.sync_active();
            // Under F5 the tab come to the front is the one presented, keyboard and all.
            if app.presenting.get().is_some() {
                app.focus_presented();
            }
            app.save_session_soon();
        }
    ));
    // Double-clicking a tab is what makes a preview tab a real one, which is VS Code's gesture
    // for it, and on a kept tab it reveals the file in the sidebar. A pane holding one tab hides
    // its bar, so there is nothing to double-click there — and nothing to protect either, since a
    // preview tab is only ever replaced by the next one.
    pane.on_tab_double_click(glib::clone!(
        #[weak]
        app,
        move |page| app.tab_double_clicked(page)
    ));
    // The placeholder is a property of the window, not of one pane: it shows only when no pane
    // has anything left to show, which with panes that close themselves means the last one.
    pane.tabs.connect_n_pages_notify(glib::clone!(
        #[weak]
        app,
        move |_| app.sync_panes()
    ));
    // A tab let go outside every tab bar. libadwaita reads that as "detach into a window of its
    // own" and this is the only public way to give a dragged page a view again, so a drop on one
    // of our pane zones — outside every tab bar as far as libadwaita knows — arrives here too.
    pane.tabs.connect_create_window(glib::clone!(
        #[weak]
        app,
        #[upgrade_or]
        None,
        move |view| {
            // `None` is an error here: a tab always lands somewhere.
            let Some(shell) = app.shell.upgrade() else {
                return Some(view.clone());
            };
            if let Some(aimed) = shell.where_to_land() {
                return Some(aimed);
            }
            // Back where it came from. Let go outside every window, it moves on from there into a
            // window of its own as Move to New Window takes it (`Shell::landed`); let go inside one
            // on nothing that takes it, which X11 asks a window for too, it stays.
            if !shell.pointer_inside() {
                shell.apart.replace(Some(view.clone()));
            }
            Some(view.clone())
        }
    ));
    // Where a drag ends: the split the drop asked for, and the move into this window's
    // bookkeeping when the page came out of another one — libadwaita's tab bars take a foreign
    // page natively, so a note of vault A would otherwise land under window B's `docs`, session
    // and backlinks.
    pane.tabs.connect_page_attached(glib::clone!(
        #[weak]
        app,
        #[weak]
        pane,
        move |_, page, _| {
            if let Some(shell) = app.shell.upgrade() {
                shell.landed(&app, &pane, page);
            }
            app.hold_pinned_soon(&pane, page);
        }
    ));
    // A tab moved along the bar — dragged, or by the bar's own `Ctrl+Shift+PageUp` — stays on
    // its side of the pinned ones, and so does one arriving from another pane, above.
    pane.tabs.connect_page_reordered(glib::clone!(
        #[weak]
        app,
        #[weak]
        pane,
        move |_, page, _| app.hold_pinned_soon(&pane, page)
    ));
    // A pane that has just lost its last page has nothing left to be. Closing it from an idle
    // rather than here, because this also fires in the middle of `transfer_page`, which is still
    // holding the page when the source view reports it gone.
    pane.tabs.connect_page_detached(glib::clone!(
        #[weak]
        app,
        #[weak]
        pane,
        move |tabs, page, _| {
            if let Some(next) = pane.dragged_survivor(page) {
                let (pane, page) = (pane.clone(), page.clone());
                glib::idle_add_local_once(move || {
                    if !pane.has(&page) && pane.has(&next) {
                        pane.tabs.set_selected_page(&next);
                    }
                });
            }
            if tabs.n_pages() > 0 {
                return;
            }
            let app = Rc::downgrade(&app);
            glib::idle_add_local_once(move || {
                let Some(app) = app.upgrade() else { return };
                if pane.tabs.n_pages() == 0 {
                    app.close_pane(&pane);
                }
            });
        }
    ));
    // libadwaita sets this on *every* tab view when a tab drag starts anywhere, which is the only
    // notice we get that a drag is in flight and the drop sheets should go up.
    pane.tabs.connect_is_transferring_page_notify(glib::clone!(
        #[weak]
        app,
        move |tabs| app.set_drop_active(tabs.is_transferring_page())
    ));
    // A press on a pane's tab bar is the reader going to that pane, as VS Code's editor groups
    // have it: the pane becomes the active one and its document takes the keyboard, which a tab
    // picked there used to leave, with the typing, in the pane it was in. Capture phase, ahead of
    // the tab that takes the press, and without claiming it.
    let press = gtk::GestureClick::builder()
        .button(gdk::BUTTON_PRIMARY)
        .propagation_phase(gtk::PropagationPhase::Capture)
        .build();
    press.connect_pressed(glib::clone!(
        #[weak]
        app,
        #[weak]
        pane,
        move |_, _, _, _| {
            if app.set_active_pane(&pane) {
                app.sync_active();
            }
            if !app.keyboard_pane().is_some_and(|k| Rc::ptr_eq(&k, &pane)) {
                return app.focus_document(&pane);
            }
            // From within the pane, a tab the press brings to the front takes the keyboard too,
            // wherever libadwaita leaves it (on that tab's label once a label has it), so a shell
            // clicked to is typed into. The tab in front pressed again keeps it on its label,
            // which is how a click takes the keyboard from a shell (DESIGN.md, Terminal). From an
            // idle, the press being libadwaita's to handle first.
            let front = pane.tabs.selected_page();
            glib::idle_add_local_once(glib::clone!(
                #[weak]
                app,
                #[weak]
                pane,
                move || {
                    if pane.tabs.selected_page() != front {
                        app.focus_document(&pane);
                    }
                }
            ));
        }
    ));
    pane.bar.add_controller(press);
    // So is a press anywhere in its document, whatever the tab is (DESIGN.md, Tabs). A note's
    // view or a PDF takes the keyboard of itself, which the focus below hears, but an image or a
    // status page takes none: the press makes the pane the active one, ahead of whatever it
    // presses (a ring's tool acts on the active tab), and once it has landed the document takes
    // the keyboard if nothing in the pane did. Capture phase and unclaimed, as above.
    let press = gtk::GestureClick::builder()
        .button(0)
        .propagation_phase(gtk::PropagationPhase::Capture)
        .build();
    press.connect_pressed(glib::clone!(
        #[weak]
        app,
        #[weak]
        pane,
        move |_, _, _, _| {
            if app.set_active_pane(&pane) {
                app.sync_active();
            }
            glib::idle_add_local_once(glib::clone!(
                #[weak]
                app,
                #[weak]
                pane,
                move || {
                    if !app.keyboard_pane().is_some_and(|k| Rc::ptr_eq(&k, &pane)) {
                        app.focus_document(&pane);
                    }
                }
            ));
        }
    ));
    pane.tabs.add_controller(press);
    // Clicking into a pane's editor makes it the one a note opens into, the same as picking one
    // of its tabs does.
    let focus = gtk::EventControllerFocus::new();
    focus.connect_enter(glib::clone!(
        #[weak]
        app,
        #[weak]
        pane,
        move |_| {
            app.reader_in(&pane);
            if app.set_active_pane(&pane) {
                app.sync_active();
            }
        }
    ));
    pane.widget().add_controller(focus);
    wire_pane_drops(app, pane);
}

/// The drop zones on one pane: the pointer picks an edge or the middle, and letting go there
/// either splits the pane or drops into it.
fn wire_pane_drops(app: &Rc<App>, pane: &Rc<Pane>) {
    pane.drop.connect_motion(glib::clone!(
        #[weak]
        app,
        #[weak]
        pane,
        #[upgrade_or]
        gdk::DragAction::empty(),
        move |target, x, y| {
            let Some(drop) = target.current_drop() else {
                pane.show_zone(None);
                return gdk::DragAction::empty();
            };
            let (w, h) = pane.size();
            let zone = panes::zone(x, y, w, h);
            // A row from another window's tree names a file from outside this vault, which opens
            // here as a tab dragged in would and goes into nothing the pane shows.
            let middle = zone == Zone::Here && app.dragged_from().is_none();
            // Files rows over what takes a reference to them: with Shift a caret where it would
            // go, in place of the shade; without, the shade and a hint that Shift writes one.
            let reference = middle
                .then(|| app.reference_at(&pane, &drop, (x, y)))
                .flatten();
            let caret = reference
                .as_ref()
                .filter(|r| r.shift)
                .and_then(|r| app.reference_caret(&pane, r, (x, y)));
            pane.show_caret(caret);
            pane.show_tip(
                reference
                    .as_ref()
                    .filter(|_| caret.is_none())
                    .map(|r| r.hint()),
            );
            // A PDF from the tree over the middle of another PDF goes in between its pages: a
            // line there says where, in place of the shade.
            let gap = (middle && caret.is_none())
                .then(|| app.pdf_drop(&pane, target, None, (x, y)))
                .flatten()
                .map(|(_, _, gap)| gap);
            app.show_pdf_drop(&pane, gap);
            // An image from the tree over a PDF's page lands on it as a picture, under the
            // pointer: no shade says it would open.
            let picture = (middle && caret.is_none())
                .then(|| app.picture_drop(&pane, target, None, (x, y)))
                .flatten()
                .is_some();
            // A folder or a marked set opens in no pane: only a reference takes one.
            let tab = drop.formats().contains_type(adw::TabPage::static_type());
            let row = refer::one_file(&drop).and_then(|rel| app.row_key(rel));
            let opens = tab || row.is_some();
            let shade = opens && gap.is_none() && !picture && caret.is_none();
            pane.show_zone(shade.then_some(zone));
            if !opens && caret.is_none() {
                return gdk::DragAction::empty();
            }
            // A tab moves; a row is only read, so it asks for a copy, leaving the move to say
            // Shift is held (`refer.rs`), which a compositor would otherwise pick for us.
            let offered = drop.actions();
            let copied = !tab && offered.contains(gdk::DragAction::COPY);
            match !copied && offered.contains(gdk::DragAction::MOVE) {
                true => gdk::DragAction::MOVE,
                false => gdk::DragAction::COPY,
            }
        }
    ));
    pane.drop.connect_leave(glib::clone!(
        #[weak]
        app,
        #[weak]
        pane,
        move |_| {
            pane.show_zone(None);
            pane.show_caret(None);
            pane.show_tip(None);
            app.show_pdf_drop(&pane, None);
        }
    ));
    // A tree row let go on the bar itself opens in that pane, which is the shortest way to say
    // "over there" and the one libadwaita already draws an insertion point for.
    pane.bar
        .setup_extra_drop_target(gdk::DragAction::COPY, &[String::static_type()]);
    // Preloaded only for the answer below, which refuses a remote vault's row of another window
    // while it hovers.
    pane.bar.set_extra_drag_preload(true);
    pane.bar.connect_extra_drag_value(glib::clone!(
        #[weak]
        app,
        #[upgrade_or]
        gdk::DragAction::empty(),
        move |_, _, value| {
            let rel = value.and_then(|value| value.get::<String>().ok());
            match rel.and_then(|rel| app.row_key(rel)) {
                Some(_) => gdk::DragAction::COPY,
                None => gdk::DragAction::empty(),
            }
        }
    ));
    pane.bar.connect_extra_drag_drop(glib::clone!(
        #[weak]
        app,
        #[weak]
        pane,
        #[upgrade_or]
        false,
        move |_, hovered, value| {
            let rel = value.get::<String>().ok();
            let Some(rel) = rel.and_then(|rel| app.row_key(rel)) else {
                return false;
            };
            // As a drop on the pane's middle does (`App::dropped`).
            if app.set_active_pane(&pane) {
                app.sync_active();
            }
            app.open_path(&rel);
            keep_in_front(&app, &pane, hovered, rel);
            true
        }
    ));
    pane.drop.connect_drop(glib::clone!(
        #[weak]
        app,
        #[weak]
        pane,
        #[upgrade_or]
        false,
        move |target, value, x, y| {
            let (w, h) = pane.size();
            let zone = panes::zone(x, y, w, h);
            // Belt and braces: the drag is over whatever the source has to say about it, and a
            // sheet left up would swallow every click meant for the editor under it.
            app.set_drop_active(false);
            app.show_pdf_drop(&pane, None);
            // As over it: another window's row only opens (`App::row_key`).
            let middle = zone == Zone::Here && app.dragged_from().is_none();
            let reference = middle
                .then(|| target.current_drop())
                .flatten()
                .and_then(|drop| app.reference_at(&pane, &drop, (x, y)))
                .filter(|r| r.shift);
            if let Some(reference) = reference {
                return app.refer(&pane, reference, (x, y));
            }
            // A folder's or a marked set's drag reads as their files' paths in a `String` too,
            // which no pane opens or puts in between a PDF's pages.
            let file = target.current_drop().and_then(|d| refer::one_file(&d));
            if value.get::<adw::TabPage>().is_err() && file.is_none() {
                return false;
            }
            let into = middle
                .then(|| app.pdf_drop(&pane, target, Some(value), (x, y)))
                .flatten();
            if let Some((pdf, from, gap)) = into {
                app.import_pdf(&pdf, Some(gap), &from);
                return true;
            }
            let picture = middle
                .then(|| app.picture_drop(&pane, target, Some(value), (x, y)))
                .flatten();
            if let Some((pdf, from, under)) = picture {
                app.insert_picture(&pdf, &from, under);
                return true;
            }
            app.dropped(&pane, zone, value)
        }
    ));
}

/// How long a drag rests on a tab before libadwaita selects it (`DROP_SWITCH_TIMEOUT` in
/// `adw-tab-box.c`).
const DROP_SWITCH: Duration = Duration::from_millis(500);

/// Keep the tab `key` opens in front of `hovered`, the tab of `pane`'s bar its row was let go on.
/// libadwaita selects the tab a drag rests on after [`DROP_SWITCH`], and a drop does not cancel
/// that wait, so a row let go sooner would land behind it (ISSUES.md, libadwaita). For that long
/// such a switch is undone.
fn keep_in_front(app: &Rc<App>, pane: &Rc<Pane>, hovered: &adw::TabPage, key: String) {
    let handler = pane.tabs.connect_selected_page_notify(glib::clone!(
        #[weak]
        app,
        #[weak]
        pane,
        #[strong]
        hovered,
        move |tabs| {
            if tabs.selected_page().as_ref() != Some(&hovered) {
                return;
            }
            let Some(page) = app.doc_for(&key).map(|doc| doc.page().clone()) else {
                return;
            };
            // Selected once this notify is over: one made inside it sends its own notify only
            // afterwards, past the flag that keeps it out of Back. Still ahead of the frame, so
            // the switch is never on screen.
            let (app, pane) = (app.clone(), pane.clone());
            glib::idle_add_local_full(glib::Priority::HIGH_IDLE, move || {
                if pane.has(&page) {
                    app.navigating.set(true);
                    pane.tabs.set_selected_page(&page);
                    app.navigating.set(false);
                }
                glib::ControlFlow::Break
            });
        }
    ));
    let tabs = pane.tabs.clone();
    glib::timeout_add_local_once(DROP_SWITCH, move || tabs.disconnect(handler));
}

/// A window showing No File Open has no pane on screen to take a dragged tab or a file's row: its
/// placeholder takes one into the pane behind it, as that pane's middle would (`App::dropped`).
///
/// On the stack rather than the placeholder: the tab landing swaps the placeholder out, and a
/// drop target unmapped during its drop finishes the drop a second time, which libadwaita takes
/// as a second landing of the same tab.
fn wire_empty_drop(app: &Rc<App>) {
    let drop = gtk::DropTarget::new(
        glib::Type::INVALID,
        gdk::DragAction::MOVE | gdk::DragAction::COPY,
    );
    drop.set_types(&[adw::TabPage::static_type(), String::static_type()]);
    drop.connect_accept(glib::clone!(
        #[weak]
        app,
        #[upgrade_or]
        false,
        move |_, drop| {
            let tab = drop.formats().contains_type(adw::TabPage::static_type());
            let row = || refer::one_file(drop).and_then(|rel| app.row_key(rel));
            app.content.visible_child_name().as_deref() == Some("empty") && (tab || row().is_some())
        }
    ));
    drop.connect_drop(glib::clone!(
        #[weak]
        app,
        #[upgrade_or]
        false,
        move |_, value, _, _| app.dropped(&app.pane(), Zone::Here, value)
    ));
    app.content.add_controller(drop);
}

pub fn wire_window(app: &Rc<App>) {
    // The bottom bar of an `AdwToolbarView` is a `GtkWindowHandle`, so a secondary press anywhere
    // in it asks the shell for the window menu — Restore / Minimize / Maximize / Close under a
    // footer that is one line of the document's own facts. Claim the press and do nothing with it.
    // Only button 3: dragging the window by the bar is button 1 and is left alone.
    let quiet = gtk::GestureClick::new();
    quiet.set_button(gdk::BUTTON_SECONDARY);
    quiet.connect_pressed(|gesture, _, _, _| {
        gesture.set_state(gtk::EventSequenceState::Claimed);
    });
    app.statusbar.widget().add_controller(quiet);
    wire_empty_drop(app);

    // Find searches the column the keyboard is in (user decision 2026-11-06): the keyboard moved
    // into another column of a comparison, a merge or a staged change points its pane's bar there.
    app.window.connect_focus_widget_notify(glib::clone!(
        #[weak]
        app,
        move |_| {
            let Some(pane) = app.keyboard_pane() else {
                return;
            };
            let moved = app
                .focused()
                .is_some_and(|focus| focus.is::<sourceview5::View>())
                && app.finder_of(&pane).is_some_and(|finder| {
                    !pane
                        .find
                        .finder()
                        .is_some_and(|mine| Rc::ptr_eq(&mine, &finder))
                });
            if moved {
                app.retarget_find(&pane);
            }
        }
    ));

    // The `Ctrl+Tab` card: a row clicked ends the chord there, a click beside it where it began.
    let weak = Rc::downgrade(app);
    app.switcher.connect_pick(move |at| {
        if let Some(app) = weak.upgrade() {
            app.pick_cycle(at);
        }
    });
    let weak = Rc::downgrade(app);
    app.switcher.connect_dismiss(move || {
        if let Some(app) = weak.upgrade() {
            app.cancel_cycle();
        }
    });

    // Stop / Resume beside the indexing readout. Both are round trips on a remote vault, whose
    // walk runs on the host, so neither is made on the main loop.
    //
    // Resume says so at once — a walk is starting, and a second press would post a second one.
    // Stop does not: the walk runs until the batch it is on commits, and it is still Stop until
    // the worker answers with a reconcile that says it stopped.
    app.statusbar.index_control().connect_clicked(glib::clone!(
        #[weak]
        app,
        move |_| {
            let (Some(vault), weak) = (app.vault().cloned(), Rc::downgrade(&app)) else {
                return;
            };
            let resume = app.statusbar.indexing() == statusbar::Indexing::Paused;
            if resume {
                app.statusbar.set_indexing(statusbar::Indexing::Running);
            }
            glib::spawn_future_local(async move {
                let asked = crate::work::attempt("reach the vault", move || match resume {
                    true => vault.resume_indexing(),
                    false => vault.stop_indexing(),
                })
                .await;
                if let (Err(why), Some(app)) = (asked, weak.upgrade()) {
                    app.toast(&why);
                }
            });
        }
    ));

    // The PDF text line's Stop, a round trip on a remote vault too. The line goes at once: the
    // pass ends with the page it is on, and says so.
    app.statusbar
        .pdf_text_control()
        .connect_clicked(glib::clone!(
            #[weak]
            app,
            move |_| {
                let (Some(vault), weak) = (app.vault().cloned(), Rc::downgrade(&app)) else {
                    return;
                };
                app.statusbar.set_pdf_text(None);
                glib::spawn_future_local(async move {
                    let asked =
                        crate::work::attempt("reach the vault", move || vault.stop_pdf_text())
                            .await;
                    if let (Err(why), Some(app)) = (asked, weak.upgrade()) {
                        app.toast(&why);
                    }
                });
            }
        ));

    // The diagnostic count is also the switch that keeps what it counts out of the text: the
    // squiggles, the gutter marks and the messages at the ends of the lines all go, while the
    // count itself and the hover stay, so a diagnostic that is in the way is still readable by
    // pointing at its line. Per tab, as everything else in that corner of the bar is.
    //
    // A PDF's page count opens the page commands instead, acting on the page it names: the same
    // three the page's own menu offers. Parented on the button, as the zoom's menu is below, and
    // opening upwards, the bar being the window's bottom edge.
    app.statusbar.facts_control().connect_clicked(glib::clone!(
        #[weak]
        app,
        move |button| {
            if app.active_pdf().is_some() {
                let menu = gio::Menu::new();
                for action in pdftab::PAGE_ACTIONS {
                    menu.append(Some(label_of(action)), Some(action));
                }
                bar_menu(&app, button, &menu);
                return;
            }
            // A diagram's goes to a page too, which its `Ctrl+G` (Group) does not.
            if app.active_diagram().is_some() {
                let menu = gio::Menu::new();
                let go = "win.diagram-go-to-page";
                menu.append(Some(label_of(go)), Some(go));
                let pages = gio::Menu::new();
                for action in [
                    "win.diagram-add-page-before",
                    "win.diagram-add-page-after",
                    "win.diagram-delete-page",
                ] {
                    pages.append(Some(label_of(action)), Some(action));
                }
                menu.append_section(None, &pages);
                bar_menu(&app, button, &menu);
                return;
            }
            if let Some(notebook) = app.active_notebook() {
                notebook.hide_diagnostics(!notebook.diagnostics_hidden());
                return app.sync_status();
            }
            let Some(tab) = app.active() else {
                return;
            };
            tab.hide_diagnostics(!tab.diagnostics_hidden());
            // For the tooltip, which now offers the other half.
            app.sync_status();
        }
    ));

    // Right-click over the zoom readout: a PDF's two fitting modes, which otherwise live only in
    // the palette. Parented on the status bar's own button rather than in a header bar, so the
    // popover has a plain widget to hang off, and opening upwards as the page count's does.
    //
    // The claim comes before anything else and happens whatever the tab is. `GtkButton`'s own
    // gesture is primary-only, so without it the press bubbled past the readout into the window
    // handle above and the shell's window menu took the pointer over our popover.
    let fit = gtk::GestureClick::new();
    fit.set_button(gdk::BUTTON_SECONDARY);
    fit.connect_pressed(glib::clone!(
        #[weak]
        app,
        move |gesture, _, _, _| {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            fit_menu(&app);
        }
    ));
    app.statusbar.zoom().add_controller(fit);

    // F10's menu hangs from the main header bar, hidden while presenting, so the keyboard GTK
    // gives its button back as it closes reaches nothing: what is presented takes it instead.
    app.menu.connect_active_notify(glib::clone!(
        #[weak]
        app,
        move |menu| {
            if menu.is_active() || app.presenting.get().is_none() {
                return;
            }
            let (app, menu) = (Rc::downgrade(&app), menu.downgrade());
            glib::idle_add_local_once(move || {
                let (Some(app), Some(menu)) = (app.upgrade(), menu.upgrade()) else {
                    return;
                };
                if app.focused().is_some_and(|f| f.is_ancestor(&menu)) {
                    app.focus_presented();
                }
            });
        }
    ));

    // While presenting, a press GTK aims at the document although the status bar is up where
    // it lands (`App::bar_widget_at` says when) goes to the bar instead: a click activates the
    // control there, a right-click on the zoom readout opens its menu. On the content, in the
    // capture phase, so it sees only presses aimed past the bar, and before the document does.
    let stray = gtk::GestureClick::builder()
        .button(0)
        .propagation_phase(gtk::PropagationPhase::Capture)
        .build();
    stray.connect_pressed(glib::clone!(
        #[weak]
        app,
        move |gesture, _, x, y| {
            let Some(picked) = gesture
                .widget()
                .and_then(|content| app.bar_widget_at(&content, x, y))
            else {
                return;
            };
            gesture.set_state(gtk::EventSequenceState::Claimed);
            let zoom = app.statusbar.zoom();
            match gesture.current_button() {
                // The label under the pointer has no activation; the button around it has.
                gdk::BUTTON_PRIMARY => {
                    let bar = app.statusbar.widget();
                    let _ = std::iter::successors(Some(picked), |w| w.parent())
                        .take_while(|w| w != bar)
                        .find(|w| w.activate());
                }
                gdk::BUTTON_SECONDARY if picked == *zoom || picked.is_ancestor(zoom) => {
                    fit_menu(&app)
                }
                _ => {}
            }
        }
    ));
    if let Some(content) = app.toolbar.content() {
        content.add_controller(stray);
    }

    app.sidebar_column.connect_visible_notify(glib::clone!(
        #[weak]
        app,
        move |_| {
            app.save_session_soon();
            // What follows the caret only while on screen catches up as the sidebar comes up.
            app.follow_outline();
            app.follow_references();
            app.refresh_goals();
            if app.sidebar_column.is_visible() {
                app.sync_terminal_git();
            }
        }
    ));

    // The mouse's back and forward buttons. GTK's own gestures stop at button 3, and a
    // `GtkGestureClick` beside a widget that claims the sequence never sees the press at all
    // (paned.rs says why), so one capture-phase legacy controller on the window is where these
    // can be seen. It goes through the GAction rather than calling the reader directly, which is
    // what gives a mouse click the chrome reveal and the palette bookkeeping a chord gets.
    let nav = gtk::EventControllerLegacy::new();
    nav.set_propagation_phase(gtk::PropagationPhase::Capture);
    nav.connect_event(glib::clone!(
        #[weak]
        app,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, event| {
            let pressed = match event.event_type() {
                gdk::EventType::ButtonPress => true,
                gdk::EventType::ButtonRelease => false,
                _ => return glib::Propagation::Proceed,
            };
            let button = event
                .downcast_ref::<gdk::ButtonEvent>()
                .map(|event| event.button());
            let Some(action) = button.and_then(nav_action) else {
                return glib::Propagation::Proceed;
            };
            if pressed {
                let _ = WidgetExt::activate_action(&app.window, action, None);
            }
            // The release goes with the press, or whatever is under the pointer sees half a click.
            glib::Propagation::Stop
        }
    ));
    app.window.add_controller(nav);

    // A click on chrome that takes no focus — a header bar, the title, the status bar, the empty
    // end of a tab bar — takes the keyboard from a shell, so the window's chords apply again
    // (DESIGN.md, Terminal). Settled on the release, so a press that drags the window or a divider
    // changes nothing, nor one whose target takes the keyboard; and only in the active window, so
    // the click bringing it back to the front leaves the shell typing. A legacy controller, as
    // `nav` is, for the presses a widget claims.
    let chrome = gtk::EventControllerLegacy::new();
    chrome.set_propagation_phase(gtk::PropagationPhase::Capture);
    let pressed: RefCell<Option<(gtk::Widget, (f64, f64))>> = RefCell::default();
    chrome.connect_event(glib::clone!(
        #[weak]
        app,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, event| {
            let primary = event
                .downcast_ref::<gdk::ButtonEvent>()
                .is_some_and(|event| event.button() == gdk::BUTTON_PRIMARY);
            match event.event_type() {
                gdk::EventType::ButtonPress if primary => {
                    *pressed.borrow_mut() = shell_left(&app, event);
                }
                gdk::EventType::ButtonRelease if primary => {
                    let slop = f64::from(app.window.settings().gtk_dnd_drag_threshold());
                    if let Some((shell, (x, y))) = pressed.take()
                        && app.focused().as_ref() == Some(&shell)
                        && event
                            .position()
                            .is_some_and(|(to_x, to_y)| (to_x - x).hypot(to_y - y) <= slop)
                    {
                        gtk::prelude::GtkWindowExt::set_focus(&app.window, None::<&gtk::Widget>);
                    }
                }
                _ => {}
            }
            glib::Propagation::Proceed
        }
    ));
    app.window.add_controller(chrome);

    // Every divider in the window: double-click resets it, and it thickens while dragged.
    paned::watch(
        app.window.upcast_ref(),
        glib::clone!(
            #[weak]
            app,
            move |divider: &gtk::Paned| {
                if divider == &app.split {
                    divider.set_position(Session::default().sidebar_width);
                } else if !app
                    .sidebar
                    .get()
                    .is_some_and(|sidebar| sidebar.reset_divider(divider))
                {
                    // A divider nobody claims (the pane splitters to come) has no remembered
                    // default, so half of its own extent is the reset.
                    let extent = match divider.orientation() {
                        gtk::Orientation::Vertical => divider.height(),
                        _ => divider.width(),
                    };
                    divider.set_position(extent / 2);
                }
            }
        ),
    );

    // Same rule on the way out of the window: the first buffer that cannot be written stops the
    // close and asks. Answering Discard or Overwrite closes the window again, which picks up
    // where this left off.
    app.window.connect_close_request(glib::clone!(
        #[weak]
        app,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_| {
            // git before any buffer: a pull or a switch still rewriting files must not race the
            // writes below, so the close waits for it and flushes once it is over.
            if let Some(git) = app.git.get()
                && git.busy()
            {
                if !git.closing() {
                    close_after_git(&app, git);
                }
                return glib::Propagation::Stop;
            }
            for tab in app.open_tabs().iter().filter(|t| t.save.modified.get()) {
                let Err(e) = app.flush_tab(tab) else {
                    continue;
                };
                app.ask_unsaved(tab, &e, |app, close| match close {
                    true => app.window.close(),
                    false => app.keep_open(),
                });
                return glib::Propagation::Stop;
            }
            if quitting_asks(&app, &app.diagrams()) || quitting_asks(&app, &app.notebooks()) {
                return glib::Propagation::Stop;
            }
            // The process ends when this returns, and a drawn-on PDF's write lives on the
            // render thread, so it is waited for rather than left to be killed.
            for pdf in app.pdfs() {
                pdf.flush_blocking();
            }
            if !app.editors_closed() {
                return glib::Propagation::Stop;
            }
            // The close is certain now: a fetch or a push still running is stopped, not waited for.
            if let Some(git) = app.git.get() {
                git.stop();
            }
            app.stop_fetches();
            app.save_session();
            app.release_shells();
            glib::Propagation::Proceed
        }
    ));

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

    // A step through the document fades the chrome as typing does, heard here before the view
    // it goes to can take it: a column of carets and a PDF's own keys both use up the arrows.
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(glib::clone!(
        #[weak]
        app,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |keys, key, _, state| {
            app.on_key(key, state);
            // A held `Ctrl+Tab` is what is up while it is held, ahead of presentation: Escape
            // takes the chord back and nothing else.
            if key == gdk::Key::Escape && (app.cancel_cycle() || escape_first(&app)) {
                return glib::Propagation::Stop;
            }
            // A session's chords, ahead of presentation's F5 and of whatever has the keyboard.
            if let Some(action) = keys
                .current_event()
                .and_then(|event| session_chord(&app, &event))
            {
                let _ = WidgetExt::activate_action(&app.window, action, None);
                return glib::Propagation::Stop;
            }
            // Presentation's own chord leaves it from a presented shell too, which is handed
            // every chord outside its reserved set, F5 included (`actions::reserved`).
            if app.presenting.get().is_some()
                && keys
                    .current_event()
                    .is_some_and(|event| ends_presenting(&app, &event))
            {
                app.set_presenting(false);
                return glib::Propagation::Stop;
            }
            // `L` puts the laser pointer up or away over the presented document, here ahead of
            // a presented diagram, which takes every key, unless what has the keyboard there
            // types it (`laser::types`), where the palette's Laser Pointer does.
            if app.presenting.get().is_some()
                && laser::is_key(key, state)
                && gtk::prelude::GtkWindowExt::focus(&app.window).is_some_and(|focus| {
                    focus.is_ancestor(app.pane().widget()) && !laser::types(&focus)
                })
            {
                let _ = WidgetExt::activate_action(&app.window, "win.laser", None);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        }
    ));
    // The other half of `Ctrl+Tab`: an action activation says nothing about the modifier still
    // being down, so the release is what commits the tab the chord landed on to the front of the
    // pane's order. Capture phase at the window, like the press above, because the release goes to
    // whatever has the keyboard and that is the document the chord has just switched to.
    keys.connect_key_released(glib::clone!(
        #[weak]
        app,
        move |_, key, _, _| {
            if matches!(key, gdk::Key::Control_L | gdk::Key::Control_R) {
                app.end_cycle();
            }
            // Shift let go takes down the start of a range the Files tree draws while it is held.
            if matches!(key, gdk::Key::Shift_L | gdk::Key::Shift_R)
                && let Some(tree) = app.tree.get()
            {
                tree.hide_start();
            }
        }
    ));
    app.window.add_controller(keys);
    // A chord whose release never arrives because the window stopped being the active one — a
    // dialog, another window, the session locking — ends here instead.
    app.window.connect_is_active_notify(glib::clone!(
        #[weak]
        app,
        move |window| {
            if !window.is_active() {
                app.end_cycle();
                if let Some(tree) = app.tree.get() {
                    tree.hide_start();
                }
            }
        }
    ));

    // The other half of the find bar's Escape: the bar has one of its own, but only for a key
    // pressed inside it, and the user who typed a query and went back to reading has the focus in
    // the document. Bubble phase, and a separate controller from the capture one above, so
    // everything that answers to Escape closer to the focus still gets it first — the signature
    // popover dismissing itself, a popover, a menu. With no bar up, it stops comparing.
    let escape = gtk::EventControllerKey::new();
    escape.connect_key_pressed(glib::clone!(
        #[weak]
        app,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, key, _, _| match key == gdk::Key::Escape && dismiss(&app) {
            true => glib::Propagation::Stop,
            false => glib::Propagation::Proceed,
        }
    ));
    app.window.add_controller(escape);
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
    // A note presented rendered keeps the keyboard on its page: a jump within the note, as Back
    // and Forward make, would otherwise hand it to the editor hidden under the page.
    app.window.connect_notify_local(
        Some("focus-widget"),
        glib::clone!(
            #[weak]
            app,
            move |window, _| {
                let focus = gtk::prelude::GtkWindowExt::focus(window);
                let editor: Option<gtk::Widget> = app.active().map(|tab| tab.view.clone().upcast());
                if focus.is_some() && focus == editor && app.presents_rendered(&app.pane()) {
                    app.focus_presented();
                }
            }
        ),
    );

    // Dark mode, the accent colour and the document font are pure GNOME settings; we only
    // re-colour what we drew ourselves.
    let style = adw::StyleManager::default();
    for property in ["accent-color", "dark"] {
        style.connect_notify_local(
            Some(property),
            glib::clone!(
                #[weak]
                app,
                move |_, _| {
                    // Solarized has one palette per system state, so which half is installed is
                    // decided here, before anything reads the resulting colours back out.
                    theme::refresh();
                    app.restyle_all();
                }
            ),
        );
    }
    // A terminal is code, so it follows the monospace font rather than the document one.
    style.connect_monospace_font_name_notify(glib::clone!(
        #[weak]
        app,
        move |_| {
            for term in app.terminals() {
                term.refont();
            }
        }
    ));
    style.connect_document_font_name_notify(glib::clone!(
        #[weak]
        app,
        move |_| {
            install_document_font();
            // A different document font is a different marker width, so the hanging headings
            // have to be measured again.
            for tab in app.open_tabs() {
                tab.rehang();
            }
            app.each_preview(|p| {
                p.set_zoom(app.zoom.get());
                p.restyle();
            });
        }
    ));
}

/// Consume Escape to leave presentation before other handlers. Otherwise reveal
/// chrome and let focused handlers continue. Return whether the event was consumed.
/// The shell holding the keyboard and where the press was, for a press in the active window
/// that lands outside the shell's tab: the start of a click on chrome ([`wire_window`]).
fn shell_left(app: &App, event: &gdk::Event) -> Option<(gtk::Widget, (f64, f64))> {
    let window = &app.window;
    let shell = app.focused().filter(|w| w.is::<vte4::Terminal>())?;
    if !window.is_active() || event.surface() != window.surface() {
        return None;
    }
    let (x, y) = event.position()?;
    let (dx, dy) = window.surface_transform();
    let target = window.pick(x - dx, y - dy, gtk::PickFlags::DEFAULT)?;
    let tab = |w: &gtk::Widget| w.ancestor(adw::TabView::static_type());
    (tab(&target) != tab(&shell)).then_some((shell, (x, y)))
}

pub fn escape_first(app: &Rc<App>) -> bool {
    if app.presenting.get().is_none() {
        app.show_chrome();
        return false;
    }
    // The sidebar a pane's chord brought up goes first while the keyboard is in it, else the find
    // bar, as wherever Escape is pressed, and what is presented has the keyboard back; the next
    // Escape leaves.
    let pane = app.pane();
    let sidebar = &app.sidebar_column;
    if sidebar.is_visible() && app.focused().is_some_and(|f| f.is_ancestor(sidebar)) {
        sidebar.set_visible(false);
        // At once, as the find bar hands it back: what is presented is on screen already, and a
        // key pressed right after the Escape is its own.
        if let Some(target) = keyboard_of(app, &pane) {
            target.grab_focus();
        }
        return true;
    }
    if pane.find.is_open() {
        pane.find.close();
        app.focus_presented();
        return true;
    }
    app.set_presenting(false);
    true
}

/// What takes the keyboard back in `pane` once what was over it lets go: the rendered note
/// presented over it, else the document it shows.
fn keyboard_of(app: &App, pane: &Pane) -> Option<gtk::Widget> {
    match app.presents_rendered(pane) {
        true => Some(app.preview.borrow().as_ref()?.focus_target().clone()),
        false => app.key_target(pane),
    }
}

/// Whether `event` is the chord Presentation Mode is bound to, as the table has it now.
fn ends_presenting(app: &App, event: &gdk::Event) -> bool {
    actions::is_chord(&app.config.borrow(), "win.present", event)
}

/// The session control `event` is the chord of while this window debugs. Heard here, the capture
/// phase at the window, it comes ahead of GtkPaned's `F6` and of a focused shell, the program's
/// own included, as VS Code's terminal skips its debug commands. Forward All Keys hands a shell
/// them too, and a dialog keeps them, so the rebind dialog can take `F5`.
fn session_chord(app: &App, event: &gdk::Event) -> Option<&'static str> {
    let config = app.config.borrow();
    let forwarded = config.forward_keys_to_terminal
        && matches!(
            actions::Keys::at(gtk::prelude::GtkWindowExt::focus(&app.window)),
            actions::Keys::Shell | actions::Keys::Editor
        );
    (app.debugger.running() && app.window.visible_dialog().is_none() && !forwarded)
        .then(|| actions::session_chord(&config, event))
        .flatten()
}

/// Handle unclaimed Escape: close Find, then the hosted comparison, one per press.
/// Standalone diff tabs stay open. Return whether anything closed.
pub fn dismiss(app: &App) -> bool {
    let pane = app.pane();
    if pane.find.is_open() {
        pane.find.close();
        return true;
    }
    match app.tab_of(&pane).filter(|tab| tab.hosted().is_some()) {
        Some(tab) => {
            tab.leave_compare();
            true
        }
        None => false,
    }
}

/// A PDF's and a diagram's two fitting modes, off the zoom readout; nothing for any other tab.
fn fit_menu(app: &Rc<App>) {
    let actions = match (app.active_pdf(), app.active_diagram()) {
        (Some(_), _) => ["win.pdf-fit-width", "win.pdf-fit-page"],
        (None, Some(_)) => ["win.diagram-fit-width", "win.diagram-fit-height"],
        (None, None) => return,
    };
    let menu = gio::Menu::new();
    for action in actions {
        menu.append(Some(label_of(action)), Some(action));
    }
    bar_menu(app, app.statusbar.zoom(), &menu);
}

/// Open status menus upward. Keep the presentation status bar visible while open;
/// recheck pointer hover on close (`App::hover_status`), and give the keyboard back to where it
/// was.
fn bar_menu(app: &Rc<App>, host: &impl IsA<gtk::Widget>, menu: &gio::Menu) {
    let had = app.focused().map(|w| w.downgrade());
    let popover = crate::widgets::popup_menu(host, menu, None);
    popover.set_position(gtk::PositionType::Top);
    popover.connect_closed(glib::clone!(
        #[weak]
        app,
        move |_| {
            app.hover_status(app.pointer());
            // GTK hands the keyboard to the button the menu hangs from once `closed` is over,
            // past `popup_menu`'s giving it back, and under F5 the button goes with the bar.
            let (app, had) = (Rc::downgrade(&app), had.clone());
            glib::idle_add_local_once(move || {
                let Some(app) = app.upgrade() else { return };
                let bar = app.statusbar.widget();
                if app.focused().is_some_and(|f| f.is_ancestor(bar))
                    && let Some(had) = had.and_then(|w| w.upgrade())
                {
                    had.grab_focus();
                }
            });
        }
    ));
}

/// What a tab's menu names of `doc`'s file: a preview tab's note, a terminal editor's file, and
/// nothing for a shell or a comparison.
fn tab_file(app: &App, doc: Option<Doc>) -> actions::TabFile {
    let Some(doc) = doc.and_then(rendered::note_for) else {
        return actions::TabFile::None;
    };
    let Some(key) = doc.file() else {
        return actions::TabFile::None;
    };
    let prints = export::printable(&doc);
    match app.ops() {
        Some(ops) if !doc::is_loose_key(&key) => actions::TabFile::Vault {
            rel: key.clone(),
            facts: fileops::Facts {
                at: fileops::At::Tab,
                remote: ops.vault.is_remote(),
                prints,
                dependency: in_dependency_tree(app, &key),
                ..fileops::Facts::default()
            },
        },
        _ => actions::TabFile::Loose(prints, app.listed_row(&key).is_some()),
    }
}

/// Whether `rel` lies inside a dependency tree, whose files are read and never changed: the Files
/// tree's word where it lists the row, else the disk's on a local vault. A host's file the tree
/// has not listed is taken as the reader's own.
fn in_dependency_tree(app: &App, rel: &str) -> bool {
    let listed = app
        .tree
        .get()
        .and_then(|tree| tree::find_row(tree.model(), rel))
        .and_then(|row| row.item())
        .as_ref()
        .and_then(tree::decode);
    match listed {
        Some(row) => row.dependency,
        None => {
            !app.on_host(rel)
                && accent_core::walk::unindexed(&app.root(), rel)
                    == Some(accent_core::walk::Unindexed::Dependency)
        }
    }
}

/// Right-click and Menu open the file-operations menu; Delete trashes. A key controller on the
/// tree, not a global accelerator, so Delete cannot fire while the user is typing.
pub fn wire_tree(app: &Rc<App>) {
    let Some((list, host)) = app
        .tree
        .get()
        .map(|tree| (tree.view().clone(), tree.widget().clone()))
    else {
        return;
    };

    let click = gtk::GestureClick::builder()
        .button(gdk::BUTTON_SECONDARY)
        .build();
    click.connect_pressed(glib::clone!(
        #[weak]
        app,
        move |gesture, _, x, y| {
            let Some(tree) = app.tree.get() else { return };
            gesture.set_state(gtk::EventSequenceState::Claimed);
            // No row under the pointer is the vault root — the blank area below the last row, an
            // empty vault's page, the vault's name — and that gets a menu too: it is where a note
            // is created in the vault root. A gitignored folder is the reader's own and gets the
            // whole menu like any other row, a row inside a dependency tree only what reads it
            // (`row_menu`).
            //
            // The press is in the coordinates of the host box the menu hangs off, and the row is
            // found in the list's, which move as it scrolls.
            let row = tree
                .widget()
                .compute_point(tree.view(), &gtk::graphene::Point::new(x as f32, y as f32))
                .and_then(|at| tree.row_at(at.x().into(), at.y().into()));
            let anchor = gdk::Rectangle::new(x as i32, y as i32, 1, 1);
            // The heading over the folders outside the vault is no file and has no menu.
            if row.as_ref().is_some_and(|row| row.kind == tree::HEADER) {
                return;
            }
            if let Some(ops) = app.ops() {
                let popover = row_menu(ops, tree, &row, anchor);
                pin_row(&app, &popover, row.as_ref().map(|row| row.rel.as_str()));
            }
        }
    ));
    // On the host rather than the list: an empty vault shows its page in the list's place.
    host.add_controller(click);

    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(glib::clone!(
        #[weak]
        app,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, key, _, _| {
            let Some(tree) = app.tree.get() else {
                return glib::Propagation::Proceed;
            };
            let row = tree.selected();
            // Delete takes the marked set when there is one, as the menu over it does, whichever
            // row the highlight is on.
            let marked = tree.marked();
            if key == gdk::Key::Delete
                && !marked.is_empty()
                && let Some(ops) = app.ops()
            {
                fileops::trash_all(ops, marked.into_iter().map(|(rel, _)| rel).collect());
                return glib::Propagation::Stop;
            }
            // The same rule the pointer path follows: a row in a dependency tree is listed and
            // opened, never changed, but for the tree's own folder, and one outside the vault
            // never.
            let fixed =
                |row: &tree::Row| row.outside || (row.dependency && !tree.dependency_top(row));
            if key == gdk::Key::Delete && row.as_ref().is_some_and(fixed) {
                return glib::Propagation::Proceed;
            }
            match key {
                gdk::Key::Delete => {
                    let Some(row) = &row else {
                        return glib::Propagation::Proceed;
                    };
                    if let Some(ops) = app.ops() {
                        fileops::trash(ops, &row.rel);
                    }
                }
                // Escape is how the keyboard lets a Ctrl+click selection go; with nothing marked
                // it is not ours, and whatever else answers Escape gets it.
                gdk::Key::Escape => {
                    if !tree.clear_marks() {
                        return glib::Propagation::Proceed;
                    }
                }
                // Nothing selected is the keyboard's version of a click on blank space, and it
                // gets the same root-scoped menu the pointer path shows there.
                gdk::Key::Menu => {
                    let Some(ops) = app.ops() else {
                        return glib::Propagation::Proceed;
                    };
                    let popover = row_menu(ops, tree, &row, row_anchor(tree.view(), tree.widget()));
                    pin_row(&app, &popover, row.as_ref().map(|row| row.rel.as_str()));
                }
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        }
    ));
    list.add_controller(keys);
}

/// The Keep Theirs / Keep Mine bar under a comparison's panes.
pub fn choice_row(theirs: &gtk::Button, mine: &gtk::Button) -> gtk::Widget {
    let row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(12)
        .halign(gtk::Align::End)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    row.append(theirs);
    row.append(mine);
    row.upcast()
}

/// Label conflict versions with filename and mtime. Syncthing chooses which keeps
/// the original name, so Mine is not necessarily newer; show time to distinguish them.
pub fn written_at(rel: &str, etag: &Etag) -> String {
    match glib::DateTime::from_unix_local(etag.mtime_ns / 1_000_000_000)
        .and_then(|when| when.format("%d %b %H:%M"))
    {
        Ok(when) => format!("{rel} · {when}"),
        Err(_) => rel.to_string(),
    }
}

/// Select the row beneath `popover` until its menu closes, then the row selected before.
///
/// A right-click selects nothing by itself, so the menu's target would otherwise be unlit.
/// `None` means blank space and pins no row.
fn pin_row(app: &Rc<App>, popover: &gtk::PopoverMenu, rel: Option<&str>) {
    let Some(tree) = app.tree.get() else { return };
    tree.pin(rel);
    popover.connect_closed(glib::clone!(
        #[weak]
        app,
        move |_| {
            if let Some(tree) = app.tree.get() {
                tree.pin(None);
            }
        }
    ));
}

/// Use the marked set when right-clicking it or a marked descendant; otherwise clear it.
fn marks_under(tree: &tree::Tree, row: Option<&tree::Row>) -> Vec<(String, bool)> {
    if row.is_some_and(|row| tree.is_marked(&row.rel)) {
        return tree.marked();
    }
    tree.clear_marks();
    Vec::new()
}

/// The menu for `row`: a row outside the vault and a dependency tree's row get only what reads
/// them, a dependency tree's top folder what moves the tree whole; a marked row the marked set's, only Move to… and Move to Trash where the
/// set holds such a tree; any other row and the vault root (`None`) the whole menu.
fn row_menu(
    ops: &Rc<fileops::Ops>,
    tree: &tree::Tree,
    row: &Option<tree::Row>,
    anchor: gdk::Rectangle,
) -> gtk::PopoverMenu {
    // A right-click on a marked row is about the whole set; one anywhere else is the reader
    // pointing at a single file, and forgets the marks the way a plain click does.
    let marked = marks_under(tree, row.as_ref());
    match row {
        Some(row) if row.outside => {
            let key = crate::outside::tab_key(&row.rel, ops.vault.is_remote());
            let root = tree.outside_root_of(&row.rel).as_ref() == Some(&row.rel);
            let at = (row.rel.as_str(), row.is_dir());
            fileops::outside_menu(ops, tree.widget(), at, key.as_deref(), root, anchor)
        }
        Some(row) if row.dependency && marked.is_empty() => {
            let top = tree.dependency_top(row);
            fileops::dependency_menu(ops, tree.widget(), (&row.rel, row.is_dir()), top, anchor)
        }
        _ if tree.marks_a_dependency() => fileops::whole_menu(ops, tree.widget(), &marked, anchor),
        _ => fileops::context_menu(ops, tree.widget(), clicked(row), &marked, anchor),
    }
}

/// Whether closing `page`, which holds `tab`, waits on the Unsaved Changes question: what is still
/// being typed goes in, and the edits are written first, asked about only when the write fails.
fn closing_asks<T: SavesModel>(
    app: &Rc<App>,
    tabs: &adw::TabView,
    page: &adw::TabPage,
    tab: &Rc<T>,
) -> bool {
    tab.finish_editing();
    if !tab.save_state().modified.get() {
        return false;
    }
    let Err(e) = app.flush_model(tab) else {
        return false;
    };
    let (tabs, page) = (tabs.clone(), page.clone());
    app.ask_unsaved_model(tab, &e, move |app, close| {
        if close {
            app.select_survivor(&page);
            app.forget_page(&page);
        }
        tabs.close_page_finish(&page, close);
    });
    true
}

/// [`closing_asks`] for the window's `tabs` of one kind, the window closing: the first whose
/// write fails asks, and the window closes again once that is answered.
fn quitting_asks<T: SavesModel>(app: &Rc<App>, tabs: &[Rc<T>]) -> bool {
    for tab in tabs {
        tab.finish_editing();
    }
    for tab in tabs.iter().filter(|t| t.save_state().modified.get()) {
        let Err(e) = app.flush_model(tab) else {
            continue;
        };
        app.ask_unsaved_model(tab, &e, |app, close| match close {
            true => app.window.close(),
            false => app.keep_open(),
        });
        return true;
    }
    false
}

/// A tree row as the context menu wants it: its path, and whether it is a directory. `None` stays
/// `None`, which is what the menu reads as the vault root.
fn clicked(row: &Option<tree::Row>) -> Option<(&str, bool)> {
    row.as_ref().map(|row| (row.rel.as_str(), row.is_dir()))
}

/// Where a Menu-key popover points: the focused row, or the top of the list. In `host`'s
/// coordinates, since that is what the popover is parented to.
fn row_anchor(list: &gtk::ListView, host: &gtk::Widget) -> gdk::Rectangle {
    let bounds = list.focus_child().and_then(|row| row.compute_bounds(host));
    match bounds {
        Some(r) => gdk::Rectangle::new(
            r.x() as i32,
            r.y() as i32,
            r.width() as i32,
            r.height() as i32,
        ),
        None => gdk::Rectangle::new(0, 0, 1, 1),
    }
}

/// What the status bar says while a close waits for git.
const CLOSING_AFTER_GIT: &str = "Closing when git has finished…";

/// Confirm close during a working-tree rewrite, then wait for completion; keep the
/// window on failure. Do not offer cancellation that could leave git half-finished.
fn close_after_git(app: &Rc<App>, git: &Rc<git::Panel>) {
    let dialog = dialogs::alert(
        "Git Is Updating Files",
        "Closing now could leave the repository half-updated. The window closes as soon as git \
         has finished.",
        &[
            ("cancel", "Cancel", adw::ResponseAppearance::Default),
            (
                "wait",
                "Close When Finished",
                adw::ResponseAppearance::Suggested,
            ),
        ],
        "wait",
    );
    let (weak, git) = (Rc::downgrade(app), git.clone());
    dialogs::choose(&dialog, Some(&app.window), move |response| {
        let Some(app) = weak.upgrade() else {
            return;
        };
        if response != "wait" {
            return app.keep_open();
        }
        app.statusbar.set_transfer(CLOSING_AFTER_GIT, true);
        let weak = Rc::downgrade(&app);
        git.when_done(move |ok| {
            let Some(app) = weak.upgrade() else {
                return;
            };
            app.statusbar.set_transfer(CLOSING_AFTER_GIT, false);
            match ok {
                true => app.window.close(),
                false => app.keep_open(),
            }
        });
    });
}

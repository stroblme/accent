//! Window integration for diagram opening, commands, file watching and saves through
//! the same etag gate as notes.

use accent_api::Error;
use accent_core::fs::{Digest, Etag};
use accent_drawio::File;

use super::props::Clip;
use super::{DiagramTab, Tool};
use crate::save::SavesModel;
use crate::*;

/// Embedded-image size limit; base64 adds a third to the diagram file size.
const MAX_IMAGE: usize = 2 * 1024 * 1024;

/// What reading a diagram off the disk came to.
pub(crate) enum Parsed {
    Diagram(File, Etag, Digest),
    /// Not something to draw on, and why: a status page's title and sentence.
    Refused(&'static str, String),
    /// Past its reader's budget, and why: a File Too Large page with Open Anyway.
    TooLarge(String),
    Failed(Error),
}

/// Read and parse on a worker thread, held to the reader's budget unless `whole`. A `.drawio` is
/// read whole, as no size of its own says what a diagram costs: a picture's bytes are cheap to
/// hold, while a page of cells costs their number squared to draw (2026-11-25).
fn parse(read: accent_api::Result<accent_core::fs::Read>, whole: bool) -> Parsed {
    match read {
        Ok(accent_core::fs::Read::Text(text)) => parse_text(text, whole),
        Ok(accent_core::fs::Read::Binary { .. }) => Parsed::Refused(
            "Not a Diagram",
            "A draw.io diagram must be a text file.".to_string(),
        ),
        // Only an `.xml` diagram, which is read as text is, up to the File Size Limit.
        Ok(accent_core::fs::Read::TooLarge { .. }) => {
            Parsed::TooLarge("This file is past the File Size Limit.".to_string())
        }
        Err(e) => Parsed::Failed(e),
    }
}

fn parse_text(text: accent_core::fs::Text, whole: bool) -> Parsed {
    let bytes = text.text.as_bytes();
    let file = match whole {
        true => File::from_bytes_unbounded(bytes),
        false => File::from_bytes(bytes),
    };
    match file {
        Ok(file) => Parsed::Diagram(file, text.etag, text.digest()),
        Err(accent_drawio::Error::TooLarge(why)) => Parsed::TooLarge(format!(
            "This diagram is past the reader's limit, as {why}."
        )),
        Err(e) => Parsed::Refused("Not a Diagram", format!("Could not read this file: {e}.")),
    }
}

impl App {
    /// Draw again the pictures named by a path that the file `rel` may be now that it changed,
    /// came (`added`) or went, in every open diagram, diagram comparison and note's embed of one.
    pub(crate) fn diagram_pictures_changed(&self, rel: &str, added: bool) {
        for key in super::embed::forget(rel, added) {
            self.reshow_preview_image(&key);
        }
        for doc in self.docs() {
            match doc {
                Doc::Diagram(tab) => tab.pictures_changed(rel, added),
                Doc::Diff(tab) => {
                    if let Some(drawing) = tab.drawing_face() {
                        drawing.pictures_changed(rel, added);
                    }
                }
                _ => {}
            }
        }
    }

    /// Read and parse on a worker, then open a tab once its page is ready.
    pub(crate) fn open_diagram(self: &Rc<Self>, key: &str, path: &Path, how: Opened) {
        let vault = self.vault().filter(|_| !doc::is_loose_key(key)).cloned();
        let (key, path) = (key.to_string(), path.to_path_buf());
        let whole = self.opened_whole(&key);
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let parsed = crate::work::off_thread("diagram reader", {
                let (key, path) = (key.clone(), path.clone());
                move || {
                    #[cfg(feature = "bench")]
                    crate::bench::hold(&crate::bench::SLOW_READ_MS);
                    let read = match vault {
                        Some(vault) => vault.read_text_within(&key, None),
                        None => accent_core::fs::read_text_within(&path, None).map_err(Into::into),
                    };
                    parse(read, whole)
                }
            })
            .await;
            // Its tab closed while it was on its way, or holds what an earlier read brought.
            let Some(app) = weak.upgrade().filter(|app| app.holds(&key)) else {
                return;
            };
            if let Some(parsed) = parsed {
                app.adopt_diagram(&key, &path, parsed, how);
            }
        });
    }

    /// An `.xml` file whose bytes turned out to be a diagram: parsed on a worker, then opened as
    /// one. The text is already here, read by the text tab's opener.
    pub(crate) fn open_diagram_text(
        self: &Rc<Self>,
        key: &str,
        text: accent_core::fs::Text,
        how: Opened,
    ) {
        let key = key.to_string();
        let path = self.root().join(&key);
        let whole = self.opened_whole(&key);
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let parsed =
                crate::work::off_thread("diagram reader", move || parse_text(text, whole)).await;
            if let (Some(app), Some(parsed)) = (weak.upgrade(), parsed) {
                app.adopt_diagram(&key, &path, parsed, how);
            }
        });
    }

    /// A diagram comparison's drawing, `tab`'s: its pictures read as the diagram's own tab reads
    /// them, until the Git pane says each version's revision, and the status bar's zoom readout
    /// following it.
    pub(crate) fn adopt_drawing(self: &Rc<Self>, tab: &difftab::DiffTab) {
        let Some(drawing) = tab.drawing_face() else {
            return;
        };
        let file = tab.file();
        let files = (!doc::is_loose_key(file))
            .then(|| super::files::Files::new(self.asset_resolver(), file));
        drawing.set_pictures(self.web_images.borrow().contains(file), files);
        tab.connect_drawing(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move || app.refresh_zoom()
        ));
    }

    fn adopt_diagram(self: &Rc<Self>, key: &str, path: &Path, parsed: Parsed, how: Opened) {
        let (file, etag, digest) = match parsed {
            Parsed::Diagram(file, etag, digest) => (file, etag, digest),
            Parsed::Refused(title, body) => return self.open_status(key, title, &body, false, how),
            Parsed::TooLarge(body) => {
                return self.open_status(key, "File Too Large", &body, true, how);
            }
            Parsed::Failed(e) => return self.read_failed(key, e),
        };
        let Some(held) = self.take_held(key) else {
            return;
        };
        let place = self
            .vault()
            .and_then(|v| v.session().diagram.get(key).copied())
            .unwrap_or_default();
        let tab = super::open(
            key,
            path,
            doc::file_name(key),
            &fileops::display_path(&self.root(), key),
            &held,
            (file, etag, digest),
            place,
        );
        self.wire_diagram(&tab);
        tab.allow_web(self.web_images.borrow().contains(key));
        tab.set_files(Some(super::files::Files::new(self.asset_resolver(), key)));
        // Nothing else watches a loose file: the vault's worker only reports on its own tree.
        if doc::is_loose_key(key) {
            tab.watch_file(glib::clone!(
                #[weak(rename_to = app)]
                self,
                move |tab| app.model_changed(tab)
            ));
            // Nor the pictures beside it, told as the worker tells of a vault's.
            tab.watch_pictures(glib::clone!(
                #[weak(rename_to = app)]
                self,
                move |rel: &str, added: bool| app.diagram_pictures_changed(rel, added)
            ));
        }
        {
            let config = self.config.borrow();
            tab.set_spellcheck(config.spellcheck);
            tab.set_font(config.editor_font.as_deref());
            tab.set_options(config.diagram);
        }
        let page = tab.page.clone();
        self.mark_loose(&page, key);
        self.watch_folder_of(key);
        self.docs.borrow_mut().push(Doc::Diagram(tab));
        self.landed(&page, how);
    }

    /// Follow the address a shape of `tab` links to: a file in the vault as a note's link to it,
    /// which may land in another window (`open_target`), any other file or address by the system,
    /// and a remote vault's file outside it, which names none on this machine, not at all.
    fn follow_diagram_link(self: &Rc<Self>, tab: &DiagramTab, link: &str) {
        let Some((file, anchor)) = super::link::file_link(link) else {
            return self.launch(link);
        };
        match self.linked(&tab.key(), &file) {
            Some(path) if doc::is_loose_key(&path) => {
                if let Ok(uri) = glib::filename_to_uri(&path, None) {
                    self.launch(&uri);
                }
            }
            Some(rel) => self.open_target(&format!("{rel}#{anchor}"), true),
            None => self.cannot(
                &format!("open {}", doc::file_name(&file)),
                "not in this vault",
            ),
        }
    }

    fn wire_diagram(self: &Rc<Self>, tab: &Rc<DiagramTab>) {
        let weak = Rc::downgrade(self);
        let on = move |f: fn(&Rc<App>, &Rc<DiagramTab>)| {
            let weak = weak.clone();
            move |tab: &Rc<DiagramTab>| {
                if let Some(app) = weak.upgrade() {
                    f(&app, tab);
                }
            }
        };
        tab.connect_zoom(on(|app, _| {
            app.refresh_zoom();
            app.save_session_soon();
        }));
        // A page picked from the Outline pane is a place left, as a PDF's outline row is.
        tab.connect_jump(on(|app, tab| app.mark_page(&tab.page)));
        tab.connect_uri(glib::clone!(
            #[weak(rename_to = app)]
            self,
            #[weak]
            tab,
            move |uri| app.follow_diagram_link(&tab, uri)
        ));
        tab.connect_matches(on(|app, tab| {
            if let Some(pane) = app.pane_of(&tab.page) {
                pane.find.set_matches_text(&tab.matches_label());
            }
        }));
        tab.connect_page(on(|app, _| {
            app.sync_diagram_tools();
            app.sync_status();
            app.follow_outline();
            app.save_session_soon();
        }));
        tab.connect_pages(on(|app, tab| {
            if app.is_active_diagram(tab) {
                app.sync_outline();
                app.sync_status();
            }
        }));
        // The window's Back and Forward places in the diagram follow its pages, as a PDF's do.
        let weak = Rc::downgrade(self);
        tab.connect_repaged(move |tab, map| {
            if let Some(app) = weak.upgrade() {
                app.nav.borrow_mut().repage(&tab.key(), map);
            }
        });
        tab.connect_selection(on(|_, _| {}));
        // An edit keeps a preview, as typing keeps a note's, and shows in the style editors.
        tab.connect_history(on(|app, tab| {
            if tab.history().0 {
                app.promote(&tab.page);
            }
            app.sync_styles(tab);
            if app.is_active_diagram(tab) {
                app.sync_diagram_tools();
                app.sync_history();
                app.sync_status();
            }
        }));
        tab.connect_autosave(on(|app, tab| app.save_model(tab, false)));
        tab.connect_edit_style(on(|app, tab| app.edit_style(tab)));
        tab.connect_image(on(|app, tab| app.pick_image(tab)));
        tab.connect_banner(on(|app, tab| app.resolve_model(tab)));
        // Load: remembered for the file, and the note in the preview drawn again with them.
        tab.connect_web(on(|app, tab| {
            app.web_images.borrow_mut().insert(tab.key());
            app.save_session_soon();
            tab.allow_web(true);
            app.reshow_preview_image(&tab.key());
        }));
        let weak = Rc::downgrade(self);
        tab.connect_toast(move |text| {
            if let Some(app) = weak.upgrade() {
                app.toast(text);
            }
        });
        // Into the config, to every open diagram, and onto disk a second later, as a PDF's picks.
        tab.connect_options(on(|app, tab| {
            app.config.borrow_mut().diagram = tab.options();
            app.config_changed();
        }));
        // Where the next ring opens, as a PDF's drag says.
        let weak = Rc::downgrade(self);
        tab.connect_ring_moved(move |at| {
            if let Some(app) = weak.upgrade() {
                app.ring_at.set(Some(at));
            }
        });
    }

    /// The Properties pane follows the tab in front: a diagram's own, or none.
    pub(crate) fn sync_properties(&self) {
        if let Some(sidebar) = self.sidebar.get() {
            sidebar.set_properties(self.active_diagram().map(|d| d.properties()).as_ref());
        }
    }

    pub(crate) fn active_diagram(&self) -> Option<Rc<DiagramTab>> {
        self.active_doc()?.diagram().cloned()
    }

    fn is_active_diagram(&self, tab: &Rc<DiagramTab>) -> bool {
        self.active_diagram().is_some_and(|d| Rc::ptr_eq(&d, tab))
    }

    pub(crate) fn diagram_of(&self, pane: &Pane) -> Option<Rc<DiagramTab>> {
        self.doc_of(pane)?.diagram().cloned()
    }

    pub(crate) fn diagrams(&self) -> Vec<Rc<DiagramTab>> {
        self.docs
            .borrow()
            .iter()
            .filter_map(|d| d.diagram().cloned())
            .collect()
    }

    /// The diagram commands, over the diagram in front. `false` for a name that is not one.
    pub(crate) fn diagram_action(self: &Rc<Self>, name: &str) -> bool {
        let Some(tab) = self.active_diagram() else {
            return name.starts_with("diagram-");
        };
        match name {
            "diagram-undo" => tab.undo(),
            "diagram-redo" => tab.redo(),
            "diagram-delete" => tab.delete(),
            "diagram-delete-all" => tab.delete_all(),
            "diagram-duplicate" => tab.duplicate(),
            "diagram-group" => tab.group(),
            "diagram-copy" => tab.copy(),
            "diagram-cut" => tab.cut(),
            "diagram-paste" => self.paste_diagram(&tab, false),
            "diagram-copy-position" => tab.copy_property(Clip::Position),
            "diagram-paste-position" => tab.paste_property(Clip::Position),
            "diagram-copy-size" => tab.copy_property(Clip::Size),
            "diagram-paste-size" => tab.paste_property(Clip::Size),
            "diagram-copy-style" => tab.copy_property(Clip::Style),
            "diagram-paste-style" => tab.paste_property(Clip::Style),
            // Recolour Selection: the ring's swatch of that number, as its click recolours.
            a if a.starts_with("diagram-recolour-") => {
                let n = a["diagram-recolour-".len()..].parse::<usize>().ok();
                if let Some(swatch) = n.and_then(|n| n.checked_sub(1)) {
                    tab.recolour_swatch(swatch);
                }
            }
            "diagram-ungroup" => tab.ungroup(),
            "diagram-select-all" => tab.select_all(),
            "diagram-edit-label" => tab.edit_label(),
            "diagram-clear-waypoints" => tab.clear_waypoints(),
            "diagram-reverse" => tab.reverse(),
            "diagram-next-page" => tab.step_page(true),
            "diagram-previous-page" => tab.step_page(false),
            "diagram-go-to-page" => self.open_find(crate::find::Mode::Goto),
            "diagram-fit-width" => tab.fit(super::geometry::Zoom::Width),
            "diagram-fit-height" => tab.fit(super::geometry::Zoom::Height),
            "diagram-add-page" => tab.add_page(),
            "diagram-add-page-before" => tab.insert_page(false),
            "diagram-add-page-after" => tab.insert_page(true),
            "diagram-rename-page" => self.rename_diagram_page(&tab),
            "diagram-delete-page" => tab.delete_page(),
            "diagram-move-page-up" => tab.move_page(false),
            "diagram-move-page-down" => tab.move_page(true),
            "diagram-to-front" => tab.reorder(accent_drawio::ZOrder::ToFront),
            "diagram-to-back" => tab.reorder(accent_drawio::ZOrder::ToBack),
            // One cell at a time, as draw.io enables them (`EditorUi.updateActionStates`).
            "diagram-forward" | "diagram-backward" if tab.selection().len() != 1 => {}
            "diagram-forward" => tab.reorder(accent_drawio::ZOrder::Forward),
            "diagram-backward" => tab.reorder(accent_drawio::ZOrder::Backward),
            "diagram-invert" => tab.toggle_invert(),
            // A preference, as Show Hidden Files is: every diagram and every window follow it.
            "diagram-grid" => {
                {
                    let mut config = self.config.borrow_mut();
                    config.diagram.grid = !config.diagram.grid;
                }
                self.config_changed();
            }
            "diagram-select" => self.diagram_tool(Tool::Select),
            "diagram-rect" => self.diagram_tool(Tool::Rect),
            "diagram-ellipse" => self.diagram_tool(Tool::Ellipse),
            "diagram-shape" => self.diagram_tool(Tool::Shape),
            "diagram-text" => self.diagram_tool(Tool::Text),
            "diagram-connector" => self.diagram_tool(Tool::Connector),
            "diagram-image" => {
                self.diagram_tool(Tool::Image);
                tab.ask_image();
            }
            _ => return false,
        }
        true
    }

    /// Offer insertion over a diagram alone, disabled when all its layers are hidden or locked,
    /// and clear any active insert tool, matching draw.io (`EditorUi.updateActionStates`).
    pub(crate) fn sync_diagram_tools(&self) {
        let diagram = self.active_diagram();
        let open = diagram.as_ref().is_some_and(|d| d.can_insert());
        let inserts = [
            Tool::Rect,
            Tool::Ellipse,
            Tool::Shape,
            Tool::Text,
            Tool::Connector,
            Tool::Image,
        ];
        for tool in inserts {
            let name = tool.action().trim_start_matches("win.");
            let action = self.window.lookup_action(name);
            if let Some(action) = action.and_downcast::<gio::SimpleAction>() {
                action.set_enabled(open);
            }
        }
        if let Some(d) = diagram.filter(|d| !open && d.tool() != Tool::Select) {
            d.set_tool(Tool::Select);
            self.sync_status();
        }
    }

    /// Put a tool in hand over the diagram in front. The same one twice puts it down again, and
    /// reaching one from the palette with the ring away takes the ring out, as on a PDF.
    pub(crate) fn diagram_tool(self: &Rc<Self>, tool: Tool) {
        let Some(tab) = self.active_diagram() else {
            return;
        };
        let tool = match tab.tool() == tool {
            true => Tool::Select,
            false => tool,
        };
        if tool != Tool::Select && !tab.ring_shown() {
            tab.show_ring(true, self.ring_at.get());
            self.drawing_button.set_active(true);
        }
        tab.set_tool(tool);
        self.sync_status();
    }

    fn rename_diagram_page(self: &Rc<Self>, tab: &Rc<DiagramTab>) {
        let names = tab.page_names();
        let current = names.get(tab.page_index()).cloned().unwrap_or_default();
        let entry = gtk::Entry::builder()
            .text(&current)
            .activates_default(true)
            .build();
        let dialog = adw::AlertDialog::new(Some("Rename Page"), None);
        dialog.set_extra_child(Some(&entry));
        dialog.add_responses(&[("cancel", "Cancel"), ("rename", "Rename")]);
        dialog.set_response_appearance("rename", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("rename"));
        dialog.set_close_response("cancel");
        let tab = tab.clone();
        dialogs::choose(&dialog, Some(&self.window), move |response| {
            let name = entry.text();
            if response == "rename" && !name.trim().is_empty() {
                tab.rename_page(name.trim());
            }
        });
    }

    /// Paste into a diagram: text first, as GTK's own paste reads it, a diagram in it or a text
    /// cell (`DiagramTab::paste_text`), formatted as the clipboard's HTML has it; else a picture,
    /// embedded as Add Image embeds one. `plain` is Paste as Plain Text: into the label being
    /// edited as into a note, else the text as it is in a text cell, a diagram in it included.
    pub(crate) fn paste_diagram(self: &Rc<Self>, tab: &Rc<DiagramTab>, plain: bool) {
        if plain && tab.paste_plain_label() {
            return;
        }
        let clipboard = tab.key_target().clipboard();
        let formats = clipboard.formats();
        let (app, tab) = (Rc::downgrade(self), Rc::downgrade(tab));
        glib::spawn_future_local(async move {
            let text = formats.contains_type(glib::Type::STRING);
            let html = !plain && formats.contain_mime_type(crate::clipboard::HTML);
            let picture = !plain && !text && formats.contains_type(gdk::Texture::static_type());
            let (Some(app), Some(tab)) = (app.upgrade(), tab.upgrade()) else {
                return;
            };
            if text {
                match clipboard.read_text_future().await {
                    Ok(Some(text)) => {
                        let label = match plain {
                            true => Some(accent_drawio::clipboard::text_label(&text)),
                            // A diagram in the text wins over its formatting.
                            false
                                if html && accent_drawio::clipboard::pages_in(&text).is_empty() =>
                            {
                                let html = crate::clipboard::html(&clipboard).await;
                                (html.as_deref().and_then(editor::label_markdown))
                                    .map(|md| accent_drawio::label::markdown_to_html(&md))
                            }
                            false => None,
                        };
                        tab.paste_text(&text, label);
                    }
                    Ok(None) => {}
                    Err(e) => app.cannot("paste", e),
                }
            } else if picture {
                match clipboard.read_texture_future().await {
                    Ok(Some(texture)) => {
                        let bytes = texture.save_to_png_bytes();
                        if bytes.len() > MAX_IMAGE {
                            return app.toast("Choose an image no larger than 2 MiB");
                        }
                        let size = (f64::from(texture.width()), f64::from(texture.height()));
                        tab.add_image("image/png", &bytes, size, tab.open_group());
                    }
                    Ok(None) => {}
                    Err(e) => app.cannot("paste the picture", e),
                }
            }
        });
    }

    /// The Image tool: a picture file, read on a worker, embedded in the page.
    fn pick_image(self: &Rc<Self>, tab: &Rc<DiagramTab>) {
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("Pictures"));
        for mime in [
            "image/png",
            "image/jpeg",
            "image/gif",
            "image/svg+xml",
            "image/webp",
        ] {
            filter.add_mime_type(mime);
        }
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        let dialog = gtk::FileDialog::builder()
            .title("Add Image")
            .accept_label("Add")
            .filters(&filters)
            .modal(true)
            .build();
        let (app, weak) = (Rc::downgrade(self), Rc::downgrade(tab));
        dialog.open(Some(&self.window), gio::Cancellable::NONE, move |picked| {
            let (Some(app), Some(tab)) = (app.upgrade(), weak.upgrade()) else {
                return;
            };
            tab.set_tool(Tool::Select);
            app.sync_status();
            let Some(path) = picked.ok().and_then(|f| f.path()) else {
                return;
            };
            app.embed_image(&tab, path);
        });
    }

    fn embed_image(self: &Rc<Self>, tab: &Rc<DiagramTab>, path: PathBuf) {
        let (app, weak) = (Rc::downgrade(self), Rc::downgrade(tab));
        glib::spawn_future_local(async move {
            let read = crate::work::attempt("read the picture", move || {
                let bytes = std::fs::read(&path)?;
                let mime = gio::content_type_guess(Some(&path), &bytes[..])
                    .0
                    .to_string();
                let mime = gio::content_type_get_mime_type(&mime).map_or(mime, |m| m.to_string());
                Ok::<_, std::io::Error>((mime, bytes))
            })
            .await;
            let (Some(app), Some(tab)) = (app.upgrade(), weak.upgrade()) else {
                return;
            };
            let (mime, bytes) = match read {
                Ok(read) => read,
                Err(why) => return app.toast(&why),
            };
            if bytes.len() > MAX_IMAGE {
                return app.toast("Choose an image no larger than 2 MiB");
            }
            let size = match crate::look::picture(&glib::Bytes::from(&bytes), &mime) {
                Ok(t) => (f64::from(t.width()), f64::from(t.height())),
                Err(e) if e.matches(gdk::TextureError::TooLarge) => {
                    return app.cannot("add the picture", e.message());
                }
                Err(_) => {
                    return app.cannot("add the picture", "it is not an image accent can read");
                }
            };
            tab.add_image(&mime, &bytes, size, None);
        });
    }
}

impl SavesModel for DiagramTab {
    const KIND: &'static str = "Diagram";
    type Read = Parsed;

    /// The model as it is now, written out on the worker.
    fn contents(&self) -> impl FnOnce() -> String + Send + 'static {
        let file = self.file();
        move || file.to_xml()
    }

    fn parse(_: &str, read: accent_api::Result<accent_core::fs::Read>, whole: bool) -> Parsed {
        parse(read, whole)
    }

    fn reloaded(app: &Rc<App>, tab: &Rc<Self>, read: Parsed) {
        match read {
            Parsed::Diagram(file, etag, digest) => {
                tab.reload(file, etag, digest);
                app.sync_status();
            }
            Parsed::Refused(_, why) | Parsed::TooLarge(why) => app.cannot("reload", why),
            Parsed::Failed(e) => app.cannot("reload", e),
        }
    }

    fn mark_clean(&self, etag: Etag) {
        DiagramTab::mark_clean(self, etag);
    }

    fn show_changed(&self) {
        DiagramTab::show_changed(self);
    }

    fn clear_changed(&self) {
        DiagramTab::clear_changed(self);
    }

    fn discard(&self) {
        DiagramTab::discard(self);
    }

    /// A label still being typed, which is an edit like any other.
    fn finish_editing(self: &Rc<Self>) {
        self.finish_label();
    }
}

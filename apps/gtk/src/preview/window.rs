//! Window integration for the presented note's preview and every page's wiring: links, tags,
//! images and saved searches, rendering and following the caret.

use crate::*;

impl App {
    /// Release a hidden preview after [`preview::idle_for`], its page and pictures with it.
    /// The next visible render rebuilds and scrolls to the caret. Showing cancels pending release.
    pub(crate) fn drop_preview(&self) {
        if let Some(preview) = self.preview.take() {
            preview.widget().unparent();
        }
    }

    /// The presented note's preview, built on first use.
    pub(crate) fn ensure_preview(self: &Rc<Self>) {
        if self.preview.borrow().is_some() {
            return;
        }
        let preview = self.new_preview(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move |label| app.pane().find.set_matches_text(label)
        ));
        *self.preview.borrow_mut() = Some(preview);
    }

    /// What every page of the window reaches: links, tags, images and saved searches.
    pub(crate) fn preview_wiring(self: &Rc<Self>) -> preview::Wiring {
        // A note's saved searches, never superseding the Search pane's query nor superseded.
        let vault = self.vault().cloned();
        let search: preview::SavedSearch = std::sync::Arc::new(move |query: &str, limit| {
            let answer = vault.as_ref()?.saved_search(query, limit);
            answer
                .inspect_err(|e| tracing::warn!("saved search: {e}"))
                .ok()
        });
        let app = Rc::downgrade(self);
        let with = move |f: fn(&Rc<App>, &str)| -> Rc<dyn Fn(&str)> {
            let app = app.clone();
            Rc::new(move |s: &str| {
                if let Some(app) = app.upgrade() {
                    f(&app, s);
                }
            })
        };
        preview::Wiring {
            resolve: self.asset_resolver(),
            inverted: self.inverted_images.clone(),
            web: self.web_images.clone(),
            on_open: with(|app, target| app.open_target(target, true)),
            on_tag: with(|app, tag| app.show_tag(tag)),
            on_search: with(|app, query| app.show_search(query)),
            on_invert: with(|app, key| app.invert_image(key)),
            search,
        }
    }

    /// A preview wired to the window: links, tags and images, the document zoom and column, and
    /// the wheel's zoom. `found` takes its find readout.
    pub(crate) fn new_preview(self: &Rc<Self>, found: impl Fn(&str) + 'static) -> preview::Preview {
        let preview = preview::Preview::new(&self.preview_wiring());
        preview.set_font(self.config.borrow().preview_font.as_deref());
        preview.set_zoom(self.zoom.get());
        preview.set_column(&self.config.borrow());
        // The preview follows the document zoom, so the wheel over it has to reach the same
        // setting the wheel over the editor does. Capture phase: this is the frame around the
        // page's scroller, which would scroll by a Ctrl+scroll first.
        zoom_on_wheel(
            preview.widget(),
            gtk::PropagationPhase::Capture,
            glib::clone!(
                #[weak(rename_to = app)]
                self,
                move |out| app.set_zoom(stepped_zoom(app.zoom.get(), out))
            ),
        );
        preview.connect_found(found);
        preview
    }

    /// Resolve preview assets through the vault to local files, downloading remote assets as needed.
    /// Loose notes use their own folder through assets::resolve_asset.
    pub(crate) fn asset_resolver(&self) -> Arc<crate::assets::Resolve> {
        let vault = self.vault().cloned();
        Arc::new(move |rel: &str| match &vault {
            // `fetch` refuses a `rel` that climbs out lexically, on either backend. What it
            // cannot see is a symlink *inside* the vault pointing outside it, and the answer
            // here is drawn on the page or written into an export, so that is worth one
            // `canonicalize`: a note linking `escape.png -> ~/.ssh/id_rsa` must not render it.
            // `asset` first, because `![[img.png]]` names the file the way a wikilink does
            // and the index is what knows it lives in `Attachments/`.
            Some(vault) => {
                let key = vault.asset(rel)?;
                let path = vault.fetch(&key).ok()?;
                let inside = match (path.canonicalize(), vault.root().canonicalize()) {
                    (Ok(real), Ok(root)) => real.starts_with(root),
                    // A remote vault's copy lives in the cache, not under the root, and the
                    // host already refused anything that escapes it there.
                    _ => vault.is_remote(),
                };
                inside.then_some((key, path))
            }
            None => None,
        })
    }

    /// Read `rel` again in every preview that shows it, or every file under it: it changed,
    /// came, went, moved or was inverted.
    pub fn reshow_preview_image(&self, rel: &str) {
        self.each_preview(|p| p.forget_image(rel));
    }

    /// Recolour every preview's pictures, after their look changed.
    pub fn reshow_preview_images(&self) {
        self.each_preview(|p| p.forget_images());
    }

    /// Render `tab` into the presented note's preview.
    pub fn render(self: &Rc<Self>, tab: &Rc<Tab>) {
        // A source file is no note, and is presented as it is.
        if !self.shows_preview() || !tab.flavour().is_note() {
            return;
        }
        self.ensure_preview();
        if let Some(preview) = self.preview.borrow().as_ref() {
            preview.render(&tab.rel(), &tab.text());
            preview.scroll_to_line(tab.cursor_line());
        }
    }

    pub(crate) fn clear_preview(&self) {
        if let Some(preview) = self.preview.borrow().as_ref() {
            preview.render("", "");
        }
    }

    /// Debounce preview rendering and word counting together by [`RENDER`].
    ///
    /// Both consume current buffer text. A shared timer keeps counts current without copying
    /// the entire buffer on each keystroke. A note's preview tab has a timer of its own, and is
    /// rendered whether or not the note is the tab in front.
    pub fn queue_refresh(self: &Rc<Self>, tab: &Rc<Tab>) {
        self.queue_rendered(&tab.page);
        if !self.is_active(tab) {
            return;
        }
        self.refresh.call(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move || {
                app.sync_status();
                if let Some(tab) = app.active().filter(|_| app.shows_preview()) {
                    app.render(&tab);
                }
            }
        ));
    }

    /// Keep the previews showing `tab` at its caret: its preview tab, while that is on screen and
    /// the caret was moved, or carried by an edit made where the page has not the keyboard (a box
    /// clicked on the page is no reason to leave it), and the presented one.
    pub fn sync_scroll(&self, tab: &Rc<Tab>) {
        let follows =
            |r: &Rc<crate::rendered::Rendered>| tab.caret_moved() || !r.key_target().is_focus();
        if let Some(rendered) = self.rendered_of(&tab.page).filter(follows) {
            rendered.scroll_to_line(tab.cursor_line());
        }
        if !self.shows_preview() {
            return;
        }
        if let Some(preview) = self.preview.borrow().as_ref() {
            preview.scroll_to_line(tab.cursor_line());
        }
    }
}

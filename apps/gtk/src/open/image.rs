//! Image tabs, each an image in a tab that only looks at it, decoded and recoloured off the main
//! thread, with Invert Image Colours and Copy Image.

use super::*;

impl App {
    /// An image, in a tab that only looks at it.
    pub(super) fn open_image(self: &Rc<Self>, key: &str, path: &Path, how: Opened) {
        let picture = gtk::Picture::new();
        picture.set_content_fit(gtk::ContentFit::ScaleDown);
        picture.set_can_shrink(true);
        // In a box its menu hangs from: a popover is presented again by its parent's layout
        // manager, which a picture has none of (DESIGN.md, States).
        picture.set_hexpand(true);
        picture.set_vexpand(true);
        let host = gtk::Box::new(gtk::Orientation::Vertical, 0);
        host.append(&picture);
        let scroller = gtk::ScrolledWindow::builder()
            .hexpand(true)
            .vexpand(true)
            .child(&host)
            .build();
        crate::widgets::smooth_wheel(&scroller);
        // Held back until it is decoded, the loading page up meanwhile once the open has taken a
        // moment: on a remote vault its bytes come first.
        let holder = loading::holder();
        loading::put(&holder, &scroller);
        let image = self.adopt_viewer(Doc::Image, key, &holder, doc::icon_for(key), how);
        *image.monitor.borrow_mut() = self.watch_loose(key, path);
        // An SVG is drawn at the display's scale, so a window moved onto another display draws it
        // again (`show_image` asks for the scale with the look).
        let shown = Rc::downgrade(&image);
        picture.connect_scale_factor_notify(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move |_| {
                if let Some(image) = shown.upgrade() {
                    app.show_image(&image, None);
                }
            }
        ));
        // On the scroller rather than the picture: while the image is fitted it is smaller than
        // the viewport, and a wheel over the empty space around it has to zoom too. Bubble
        // phase, ahead of the scroller's own controller, as everywhere else.
        let (viewer, pointer) = (Rc::downgrade(&image), track_pointer(&scroller));
        zoom_on_wheel(
            &scroller,
            gtk::PropagationPhase::Bubble,
            glib::clone!(
                #[weak(rename_to = app)]
                self,
                move |out| {
                    if let Some(image) = viewer.upgrade() {
                        app.zoom_image(&image, Some(out), pointer.get());
                    }
                }
            ),
        );
        // Two fingers zoom it in the wheel's tenths, around the point between them, as a PDF
        // page does; on the scroller for the same reason.
        let (viewer, pinched) = (Rc::downgrade(&image), Rc::downgrade(&image));
        zoom_on_pinch(
            &scroller,
            move || {
                pinched
                    .upgrade()
                    .and_then(|image| zoom::image_zoom(&image))
                    .unwrap_or(1.0)
            },
            glib::clone!(
                #[weak(rename_to = app)]
                self,
                move |zoom, at| {
                    if let Some(image) = viewer.upgrade()
                        && image.zoom.get() != Some(zoom)
                    {
                        app.zoom_image_to(&image, Some(zoom), Some(at));
                    }
                }
            ),
        );
        // Copy Image and Invert Image Colours, once there is an image to act on; on the scroller,
        // as the wheel, for the space around a fitted image.
        let viewer = Rc::downgrade(&image);
        let menu = gtk::GestureClick::builder()
            .button(gdk::BUTTON_SECONDARY)
            .build();
        menu.connect_pressed(glib::clone!(
            #[weak]
            scroller,
            move |menu, _, x, y| {
                let image = viewer.upgrade();
                if image.is_none_or(|image| image.image.borrow().is_none()) {
                    return;
                }
                menu.set_state(gtk::EventSequenceState::Claimed);
                let items = gio::Menu::new();
                for action in ["win.image-copy", "win.image-invert"] {
                    items.append(Some(crate::actions::label_of(action)), Some(action));
                }
                let at = graphene::Point::new(x as f32, y as f32);
                let at = scroller.compute_point(&host, &at).unwrap_or(at);
                let anchor = gdk::Rectangle::new(at.x() as i32, at.y() as i32, 1, 1);
                crate::widgets::popup_menu(&host, &items, Some(anchor));
            }
        ));
        scroller.add_controller(menu);
        // The decoder needs real bytes, and the protocol deliberately carries none.
        let viewer = Rc::downgrade(&image);
        self.local_copy(key, path, &image.page, move |app, copy| {
            let Some(image) = viewer.upgrade() else {
                return;
            };
            match copy {
                Ok(copy) => app.show_image(&image, Some(copy)),
                Err(e) => app.image_failed(&image, e),
            }
        });
    }

    /// An image's bytes did not come. One that never showed says so in its tab, its Retry
    /// fetching it again as a change on the host does; one on screen keeps what it shows.
    pub(crate) fn image_failed(self: &Rc<Self>, image: &Rc<doc::Viewer>, e: Error) {
        let Some(holder) = loading::holder_of(&image.page).filter(|_| image.size.get().is_none())
        else {
            return self.cannot("reload", e);
        };
        let (key, retry) = (image.key(), Rc::downgrade(self));
        let again = key.clone();
        self.fetch_failed(&holder, &key, &image.page, e, move || {
            if let Some(app) = retry.upgrade() {
                app.changed_on_disk(&again);
            }
        });
    }

    /// Decode or recolour an image off-thread using `read` or its cached texture.
    ///
    /// Skip unchanged appearances and apply only the latest result. If appearance changed while
    /// decoding, request another render so theme changes and inversions are retained.
    pub(crate) fn show_image(self: &Rc<Self>, image: &Rc<doc::Viewer>, read: Option<PathBuf>) {
        let reading = read.is_some();
        let (path, original) = match read {
            // What is on screen is of the old contents, so a restyle meanwhile waits for these.
            Some(path) => {
                image.image.take();
                (path, None)
            }
            None => match image.image.borrow().clone() {
                Some(read) => read,
                // Still being read, under a look its landing will find is not this one.
                None => return,
            },
        };
        let scale = picture_of(&image.page).map_or(1, |p| p.scale_factor());
        let wanted = (
            look::Look::now(),
            self.inverted_images.borrow().contains(&image.key()),
            scale,
            look::drawn_zoom(&path, image.zoom.get(), image.size.get(), scale),
        );
        if !reading && image.look.get() == Some(wanted) {
            return;
        }
        image.look.set(Some(wanted));
        let ticket = image.shows.get().wrapping_add(1);
        image.shows.set(ticket);
        let (app, image) = (Rc::downgrade(self), Rc::downgrade(image));
        glib::spawn_future_local(async move {
            let ((look, inverted, scale, zoom), from) = (wanted, path.clone());
            let shown = work::off_thread("image", move || {
                look::show(&from, original, look, inverted, scale, zoom, None)
            })
            .await;
            let (Some(app), Some(image)) = (app.upgrade(), image.upgrade()) else {
                return;
            };
            let Some(picture) = picture_of(&image.page).filter(|_| image.shows.get() == ticket)
            else {
                return;
            };
            match shown {
                Some(Ok(shown)) => {
                    picture.set_paintable(Some(&shown.paintable()));
                    // In place of the loading page, the first time.
                    if let Some(holder) = loading::holder_of(&image.page) {
                        loading::show(&holder);
                    }
                    // The size a zoomed picture asks for is worked out from its paintable, so a
                    // file of another size would be drawn at its own while the readout kept the
                    // old percentage. Asked again of this one, so the zoom means the same thing
                    // either side of a reload.
                    zoom::set_image_zoom(&picture, image.zoom.get());
                    let own = (shown.texture.width(), shown.texture.height());
                    image.size.set(Some(shown.size.unwrap_or(own)));
                    app.sync_details();
                    app.sync_image_invert();
                    *image.image.borrow_mut() = Some((path, shown.original));
                    app.show_image(&image, None);
                }
                // An SVG of HTML alone, which [`look::show`] fails as not supported.
                Some(Err(e)) if look::svg(&path) && e.matches(gio::IOErrorEnum::NotSupported) => {
                    app.open_html_svg(&image)
                }
                // A file that never showed says why in its tab, as one that never arrived does;
                // one that did keeps its last contents up.
                Some(Err(e)) if picture.paintable().is_none() => {
                    app.image_failed(&image, Core::Invalid(e.to_string()).into())
                }
                Some(Err(e)) => app.cannot("reload", e),
                None => app.cannot("reload", "the image worker stopped"),
            }
        });
    }

    /// An SVG of HTML alone, which accent draws nothing of ([`look::html_only`]): its text in a
    /// text tab in the image tab's place, as a preview where that was one, and a toast says why.
    fn open_html_svg(self: &Rc<Self>, image: &doc::Viewer) {
        let (key, page) = (image.key(), image.page.clone());
        let how = match self.pane_of(&page).and_then(|pane| pane.preview()) {
            Some(preview) if preview == page => Opened::Preview,
            _ => Opened::Kept,
        };
        self.select_survivor(&page);
        self.forget_page(&page);
        self.close_page(&page);
        self.pending.as_text(&key);
        self.open_as(&key, how);
        let name = doc::file_name(&key);
        self.toast(&format!(
            "{name} holds HTML, which Accent does not draw, so it opened as text"
        ));
    }

    /// Offer Invert Image Colours over an image alone, checked while it is inverted, and Copy
    /// Image once it is read.
    pub(crate) fn sync_image_invert(&self) {
        let image = match self.active_doc() {
            Some(Doc::Image(image)) => Some(image),
            _ => None,
        };
        let action = self.window.lookup_action("image-invert");
        if let Some(action) = action.and_downcast::<gio::SimpleAction>() {
            action.set_enabled(image.is_some());
            let inverted = image.as_ref().map(|image| image.key());
            let inverted = inverted.is_some_and(|key| self.inverted_images.borrow().contains(&key));
            action.set_state(&inverted.to_variant());
        }
        let action = self.window.lookup_action("image-copy");
        if let Some(action) = action.and_downcast::<gio::SimpleAction>() {
            action.set_enabled(image.is_some_and(|image| image.size.get().is_some()));
        }
    }

    /// Put the image in front on the clipboard as its file is, neither recoloured nor inverted:
    /// a raster's own pixels as decoded, an SVG drawn at the scale and zoom the tab draws it at,
    /// an animation's first frame.
    pub(crate) fn copy_image(&self, image: &doc::Viewer) {
        let Some((path, original)) = image.image.borrow().clone() else {
            return;
        };
        let (scale, zoom) = image.look.get().map_or((1, 1.0), |(_, _, s, z)| (s, z));
        let paper = look::Look::paper();
        crate::clipboard::set_texture(&self.window.clipboard(), move || {
            look::show(&path, original, paper, false, scale, zoom, None).map(|s| s.texture)
        });
    }

    /// Toggle key's image appearance in tabs and preview for this process, reversing theme recolouring.
    pub(crate) fn invert_image(self: &Rc<Self>, key: &str) {
        {
            let mut inverted = self.inverted_images.borrow_mut();
            if !inverted.remove(key) {
                inverted.insert(key.to_string());
            }
        }
        for image in self.images().iter().filter(|image| image.key() == key) {
            self.show_image(image, None);
        }
        self.reshow_preview_image(key);
        self.sync_image_invert();
    }

    /// Put a tab with no buffer into the window: [`App::open_image`]'s.
    fn adopt_viewer(
        self: &Rc<Self>,
        wrap: fn(Rc<doc::Viewer>) -> Doc,
        key: &str,
        child: &impl IsA<gtk::Widget>,
        icon: &str,
        how: Opened,
    ) -> Rc<doc::Viewer> {
        let page = self.tabs_for(key).append(child);
        page.set_title(doc::file_name(key));
        let tooltip = match doc::host_file_path(key) {
            Some(path) => format!("{path} (remote host)"),
            None => fileops::display_path(&self.root(), key),
        };
        page.set_tooltip(&tooltip);
        page.set_icon(Some(&gio::ThemedIcon::new(icon)));
        self.mark_loose(&page, key);
        let viewer = doc::Viewer::new(key, page.clone());
        self.watch_folder_of(key);
        self.docs.borrow_mut().push(wrap(viewer.clone()));
        self.select_new_page(&page, how);
        self.mark_opened(&page, how);
        self.save_session_soon();
        viewer
    }
}

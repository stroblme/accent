//! Build tab views, buffers, page layout, gutters, tags and editing signals.

use super::*;

/// The room above and below each line of an editor's text, in pixels.
pub(crate) const LINE_SPACING: i32 = 2;

/// Build a buffer/view over `text` for `flavour`, sharing rendering
/// with read-only diff companions so both columns match.
///
/// Every view a document is edited or read in is built here, given [`interact`] and then exactly
/// one key controller, `keys::attach` over a language's document or `keys::attach_plain` without
/// one, so the keys, the carets and the clipboard are one experience on every surface.
pub(crate) fn build(
    flavour: Flavour,
    language: Option<sourceview5::Language>,
    text: &str,
) -> (sourceview5::View, sourceview5::Buffer) {
    let buffer = sourceview5::Buffer::new(None);
    buffer.set_language(language.as_ref());
    // First: a note's heading tags set an indent too, and have to outrank these.
    wrap::install(&buffer);
    match flavour {
        Flavour::Note(_) => highlight::install_tags(&buffer),
        Flavour::Csv(_) => highlight::install_csv_tags(&buffer),
        Flavour::Code => {}
    }
    // Every flavour: a note gets diagnostics too (a dangling wikilink is one), and folds its
    // sections as a source file folds its functions.
    diagnostics::install_tags(&buffer);
    fold::install_tag(&buffer);
    buffer.set_text(text);
    // `set_text` leaves the insert mark where the text ended, so a note opened without one — every
    // note but a search hit or a template's `{{cursor}}` — had its caret on the last line while the
    // view sat at the top. Invisible in the editor, but the preview follows the caret, so a note
    // opened in Split view opened at its end.
    buffer.place_cursor(&buffer.start_iter());
    // Bracket matching is noise in prose and the point in code.
    buffer.set_highlight_matching_brackets(!flavour.is_note());
    sync_scheme(&buffer);

    // A subclass, so `Shift+Alt+Up`/`Down` can leave extra carets in the buffer. Everything else
    // in this file treats it as the plain view it is. Up and Down go by screen rows in every
    // flavour, one caret and a column alike (user decision 2026-11-03), so a wrapped line of code
    // is walked as a wrapped paragraph is.
    let view: sourceview5::View = multicaret::View::new().upcast();
    view.set_buffer(Some(&buffer));
    view.set_monospace(!flavour.is_note());
    view.add_css_class(match flavour {
        Flavour::Note(_) => "accent-doc",
        _ => "accent-code",
    });
    view.set_widget_name(&next_view_name());
    // Everything wraps. A note wraps because a line is a paragraph, and code wraps because the
    // alternative is a document that scrolls sideways: the far end of a long line is then off the
    // screen and out of the way of the eye, which is worse than a folded line. `Alt+Z` unwraps
    // the odd generated file where the columns really do mean something.
    view.set_wrap_mode(gtk::WrapMode::WordChar);
    // Tab walks a template's `{{cursor}}` stops and a completion's placeholders
    // (`Tab::push_snippet`): GtkSourceView hands a key to its snippets only with this on. With it
    // on, Tab after a word would also expand whatever snippet files GtkSourceView finds, so the
    // process's one manager is given nowhere to look, before the first Tab ever asks it.
    view.set_enable_snippets(true);
    sourceview5::SnippetManager::default().set_search_path(&[]);
    caret_to_click(&view);
    view.set_show_line_numbers(false);
    // The Indent Width preference's default, which `Tab::set_indent_width` replaces in a tab. A
    // companion beside a tab takes the tab's, and its indent level too
    // (`diff::Compare::follow_editor`), and two companions keep this, so both sides of a
    // comparison count a tab and a wrap level alike.
    view.set_tab_width(4);
    if !flavour.is_note() {
        view.set_auto_indent(true);
        view.set_indent_on_tab(true);
        view.set_smart_backspace(true);
        view.set_highlight_current_line(true);
        indent::adopt(&view, text, language.as_ref());
    }
    // Apostrophe-like page: generous side gutters, room to breathe at the ends. `set_page`,
    // called from `set_font` below, puts the zoomed values here.
    view.set_pixels_above_lines(LINE_SPACING);
    view.set_pixels_below_lines(LINE_SPACING);
    // Once the tab width is set, which the columns are counted in.
    wrap::follow(&view, flavour.is_note());
    (view, buffer)
}

/// Give a document's view what it does with the clipboard and the pointer, a tab's and a notebook
/// cell's alike: plain-text cut and copy, and the whole line with nothing selected (an editor where
/// Ctrl+X on no selection does nothing makes the user select the line first), the middle-click
/// paste styled again, a selection dragged with its folds, and in a note a URL pasted over a
/// selection linking it and formatted text pasted or dropped as its Markdown or org. Answers that
/// paste's handler, which [`paste_verbatim`] holds back.
pub(crate) fn interact(view: &sourceview5::View, flavour: Flavour) -> glib::SignalHandlerId {
    interact_with(view, Rc::new(Cell::new(flavour)), paste::converter)
}

/// [`interact`] with the flavour read off `flavour` at each paste and drop, where a tab's rename
/// changes it, and formatted text written as `convert` has that flavour write it: a diagram
/// label's own Markdown.
pub(crate) fn interact_with(
    view: &sourceview5::View,
    flavour: Rc<Cell<Flavour>>,
    convert: fn(Flavour) -> Option<paste::Convert>,
) -> glib::SignalHandlerId {
    line_clipboard(view);
    primary_paste(view);
    drag::install(view);
    paste::formatted_drop(view, flavour.clone(), convert);
    paste::formatted_paste(view, flavour, convert)
}

/// Build a tab for `key` with already-read `text`, in the tab `held` up for it.
///
/// The caller reads bytes to choose text, binary or oversized document handling before this
/// point. `key` is vault-relative, local absolute, or a remote host-file key; `root` supplies
/// paths and tooltips for vault-relative keys.
pub fn open(
    root: &Path,
    key: &str,
    text: fs::Text,
    flavour: Flavour,
    held: &crate::loading::Held,
    prefs: &Prefs,
) -> Rc<Tab> {
    let path = crate::doc::host_file_path(key)
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join(key));
    // A language for code, none for a note (our own spans do that) and none for a CSV, whose
    // `csv.lang` would colour numbers and strings underneath the column tags and fight them.
    let language = match flavour {
        Flavour::Code => guess_language(&path, &text.text),
        Flavour::Note(_) | Flavour::Csv(_) => None,
    };
    let body = Body {
        key,
        path,
        text: &text.text,
        crlf: text.crlf,
        lossy: text.lossy,
        save: SaveState::at(text.etag, text.digest()),
        scratch: None,
    };
    let tab = assemble(body, flavour, language, |column| held.fill(column), prefs);
    tab.page.set_title(crate::doc::file_name(key));
    crate::doc::set_file_icon(&tab.page, key);
    // The title is only the file name, so where the note really lives is a hover away.
    let tooltip = match crate::doc::host_file_path(key) {
        Some(path) => format!("{path} (remote host)"),
        None => crate::fileops::display_path(root, key),
    };
    tab.page.set_tooltip(&tooltip);
    tab
}

/// A tab over no file, keyed `key`, holding `text` in `language`, with `scratch` standing in for
/// its file: its name, and what takes its text where a save would write it. `page` puts the tab's
/// column into a pane. Its edits go to `scratch` [`APPLY`] after the last keystroke.
pub fn scratch(
    key: &str,
    scratch: Scratch,
    text: &str,
    language: Option<sourceview5::Language>,
    page: impl FnOnce(&gtk::Box) -> adw::TabPage,
    prefs: &Prefs,
) -> Rc<Tab> {
    let body = Body {
        key,
        path: PathBuf::new(),
        text,
        crlf: false,
        lossy: false,
        save: SaveState::default(),
        scratch: Some(scratch),
    };
    let tab = assemble(body, Flavour::Code, language, page, prefs);
    tab.page.set_title(&tab.tab_title());
    tab
}

/// What a tab is built from: its key and path, its text as read, and what stands in for a file
/// where it has none.
struct Body<'a> {
    key: &'a str,
    path: PathBuf,
    text: &'a str,
    crlf: bool,
    lossy: bool,
    save: SaveState,
    scratch: Option<Scratch>,
}

/// The tab of `body` in `flavour` and `language`, its column put into a pane by `page`.
fn assemble(
    body: Body,
    flavour: Flavour,
    language: Option<sourceview5::Language>,
    page: impl FnOnce(&gtk::Box) -> adw::TabPage,
    prefs: &Prefs,
) -> Rc<Tab> {
    let (zoom, column_width, ghost_text) = (prefs.zoom, prefs.column_width, prefs.ghost_text);
    let (view, buffer) = build(flavour, language, body.text);
    // Not valid UTF-8: what is on screen is lossy, so it must not be written back.
    if body.lossy {
        view.set_editable(false);
    }
    let (numbers, marks, diagnostics, folds) = gutters(&view, &buffer, flavour);
    // The tab's flavour, which the paste reads each time and a rename sets (`Tab::set_syntax`).
    let syntax = Rc::new(Cell::new(flavour));
    let paste_link = interact_with(&view, syntax.clone(), paste::converter);
    let Frame {
        clamp,
        scroller,
        width,
        sticky,
        sticky_bar,
        map,
        document,
    } = frame(&view);

    let banner = adw::Banner::new("");
    let Tags {
        occurrence_tag,
        reveal_tag,
        follow_tag,
        find,
    } = tags(&view, &buffer);

    let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
    column.append(&banner);
    column.append(&document);
    let page = page(&column);
    // A scratch's owner takes its text sooner than a file is written: the reader is watching it
    // land.
    let autosave = match body.scratch {
        Some(_) => APPLY,
        None => AUTOSAVE,
    };
    let tab = Rc::new(Tab {
        rel: RefCell::new(body.key.to_string()),
        path: RefCell::new(body.path),
        view: view.clone(),
        buffer: buffer.clone(),
        content: column.clone(),
        document: document.clone(),
        comparing: RefCell::new(None),
        overlays: Rc::default(),
        conflicts: crate::conflict::Conflicts::new(&view, &buffer, &scroller),
        scroller,
        clamp,
        width: width.clone(),
        zoom: Cell::new(zoom),
        column: Cell::new(column_width),
        ghost_text: Cell::new(ghost_text),
        map: map.clone(),
        numbers,
        sticky: sticky.clone(),
        sticky_bar: sticky_bar.clone(),
        head: RefCell::new(None),
        marks: marks.clone(),
        flavour: syntax,
        crlf: Cell::new(body.crlf),
        lossy: Cell::new(body.lossy),
        page,
        banner: banner.clone(),
        save: body.save,
        alerts: RefCell::new(Vec::new()),
        unread: RefCell::default(),
        drawn_as: Cell::new(None),
        find,
        occurrence_tag,
        occurrence_query: RefCell::new(None),
        reveal_tag,
        revealed: Cell::new(false),
        spell: RefCell::new(None),
        links: RefCell::new(Vec::new()),
        words: Cell::new(None),
        follow_tag,
        follow: RefCell::new(Follow::default()),
        diagnostics,
        folds: RefCell::new(Vec::new()),
        fold_renderer: folds.clone(),
        breakpoints: RefCell::new(Vec::new()),
        execution: RefCell::new(None),
        font: RefCell::new(None),
        monitor: RefCell::new(None),
        loading: Cell::new(false),
        replaced: Cell::new(0),
        snippet: RefCell::new(None),
        paste_link,
        debounce: crate::widgets::Debounce::new(DEBOUNCE),
        csv: highlight::Csv::tracking(&buffer),
        autosave: crate::widgets::Debounce::new(autosave),
        cursor: crate::widgets::Debounce::new(CURSOR),
        turn: Cell::new((false, false)),
        moved: Cell::new(false),
        refit: crate::widgets::Debounce::new(DEBOUNCE),
        on_autosave: Default::default(),
        on_edited: Default::default(),
        on_banner: Default::default(),
        on_cursor: Default::default(),
        on_follow: Default::default(),
        lang: lang::State::default(),
        scratch: body.scratch,
    });
    // One controller for the keys the popup, the signature, the ghost text, the extra carets and
    // the markdown helpers all want; `keys` is where their order is written down.
    keys::install(&tab);
    tab.find_into_folds();
    tab.set_font(prefs.font.as_deref(), zoom);
    tab.set_spellcheck(prefs.spellcheck);
    tab.set_minimap(prefs.minimap);
    tab.set_line_numbers(prefs.line_numbers);
    tab.set_indent_width(prefs.indent_width);
    if body.lossy {
        tab.show_alert(Alert::ReadOnly);
    }

    mark_tooltips(&tab);
    crate::debug::breakpoints::install(&tab);
    follow_layout(&tab, &width);

    tab.analyse();
    // `view.color()` only resolves the theme foreground once the widget is mapped. A tab added to
    // the visible TabView is mapped by `append` above, so restyle now *and* on every later map
    // (a background tab is only mapped when it is first selected). One hook for the lot: the
    // spans, the change bars, the diagnostic underlines and the fold chevrons all mix that same
    // foreground, and `Tab::restyle` is what a theme change already runs.
    tab.restyle();
    view.connect_map(glib::clone!(
        #[weak(rename_to = tab)]
        tab,
        move |_| tab.restyle()
    ));
    folds.connect_toggle(glib::clone!(
        #[weak(rename_to = tab)]
        tab,
        move |line| tab.toggle_fold(line)
    ));

    connect_buffer(&tab);
    banner.connect_button_clicked(glib::clone!(
        #[weak(rename_to = tab)]
        tab,
        move |_| tab.on_banner.emit(&tab)
    ));
    connect_view(&tab);

    tab
}

/// The gutters [`open()`] gives the view: the line numbers, the change bars, the diagnostics and the
/// fold chevrons.
fn gutters(
    view: &sourceview5::View,
    buffer: &sourceview5::Buffer,
    flavour: Flavour,
) -> (
    sourceview5::GutterRenderer,
    crate::marks::Renderer,
    diagnostics::Painted,
    crate::fold::Renderer,
) {
    let numbers = line_numbers(view, buffer);
    // Between the numbers and the text: a change bar belongs next to the line it is about.
    let marks = crate::marks::Renderer::new();
    marks.set_visible(false);
    sourceview5::prelude::ViewExt::gutter(view, gtk::TextWindowType::Left).insert(&marks, 1);
    // The diagnostic gutter and the messages at the ends of the lines. A note's own diagnostics
    // are hints, which draw neither, so it keeps a clean margin.
    view.set_show_line_marks(!flavour.is_note());
    // GtkSourceView's own renderer for them, which the call above makes: its icons go beside the
    // line's first row, as the numbers and the chevrons do, rather than in the middle of a cell
    // that also holds the blank a comparison pads the line with.
    let gutter = sourceview5::prelude::ViewExt::gutter(view, gtk::TextWindowType::Left);
    let mut child = gutter.first_child();
    while let Some(widget) = child {
        if let Some(icons) = widget.downcast_ref::<sourceview5::GutterRendererPixbuf>() {
            icons.set_alignment_mode(sourceview5::GutterRendererAlignmentMode::First);
        }
        child = widget.next_sibling();
    }
    let diagnostics = diagnostics::Painted::new(view, buffer);
    // Outside the change bars, next to the text: a chevron is about the block it opens.
    let folds = crate::fold::Renderer::new();
    sourceview5::prelude::ViewExt::gutter(view, gtk::TextWindowType::Left).insert(&folds, 2);
    (numbers, marks, diagnostics, folds)
}

/// The page around a tab's view, from [`frame`].
struct Frame {
    clamp: adw::ClampScrollable,
    scroller: gtk::ScrolledWindow,
    /// Reports the width the text can take, which nothing else does; see [`frame`].
    width: gtk::DrawingArea,
    sticky: gtk::Label,
    sticky_bar: gtk::Box,
    map: crate::minimap::Minimap,
    /// What holds the rest: the scrolled view, with the sticky title and the minimap over it.
    document: gtk::Overlay,
}

/// The page around `view`: the clamp that caps its column, the scroller, the sticky block title
/// over the top of it and the minimap over its end.
fn frame(view: &sourceview5::View) -> Frame {
    let Clamped {
        clamp,
        scroller,
        wheel,
        width,
        overlay,
    } = clamped(view);

    // The sticky block title, pinned over the top of the view. The label carries the document
    // font by name and by class, so it follows both the display-wide rule and this tab's own
    // zoom; the box under it paints the view's own background, which is what the scrolled text
    // has to disappear behind.
    let sticky = gtk::Label::builder()
        .xalign(0.0)
        .ellipsize(pango::EllipsizeMode::End)
        .single_line_mode(true)
        .margin_top(2)
        .margin_bottom(2)
        .margin_end(GUTTER)
        .build();
    sticky.add_css_class("accent-doc");
    sticky.set_widget_name(&view.widget_name());
    let sticky_bar = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .valign(gtk::Align::Start)
        .can_target(false)
        .visible(false)
        .accessible_role(gtk::AccessibleRole::Presentation)
        .build();
    sticky_bar.add_css_class("view");
    sticky_bar.append(&sticky);
    // A rule under it, or the pinned line reads as a line of the note that the one below it has
    // been scrolled halfway behind. The pane holds it off its sides, as every line across a tab.
    sticky_bar.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    overlay.add_overlay(&sticky_bar);

    // The minimap is off unless the preference says otherwise; `set_minimap` decides that, so a
    // tab that is built before the config is read still starts in a defined state.
    let map = crate::minimap::Minimap::new(view, &sticky_bar, wheel);
    map.set_visible(false);
    // It goes with the chrome while the user types (`App::hide_chrome`).
    map.add_css_class("chrome-fade");
    // Over the scroller's end rather than beside it, so the lines the scroller draws at its top
    // and bottom run across the map as well; `Tab::show_minimap` keeps the text from under it.
    map.set_halign(gtk::Align::End);
    overlay.add_overlay(&map);
    Frame {
        clamp,
        scroller,
        width,
        sticky,
        sticky_bar,
        map,
        document: overlay,
    }
}

/// A clamped column from [`clamped`]: what [`frame`] builds a tab's page on, and all a text shown
/// alone as its tab would show it needs (`DiffTab::offer_alone`).
pub(crate) struct Clamped {
    pub clamp: adw::ClampScrollable,
    pub scroller: gtk::ScrolledWindow,
    pub wheel: crate::widgets::Wheel,
    /// Reports the width the text can take, which nothing else does; see [`clamped`].
    pub width: gtk::DrawingArea,
    /// The scroller, with `width` laid over it.
    pub overlay: gtk::Overlay,
}

/// `view` in the clamp that caps its column, in a scroller.
pub(crate) fn clamped(view: &sourceview5::View) -> Clamped {
    // The clamp caps the line, the view's own margins keep it off the edge, and on a narrow
    // window the clamp simply stops applying. Its maximum is a share of the editor's own width
    // (`Config::column_width`), which `set_clamp` puts here as soon as that width is known.
    //
    // `AdwClampScrollable` and not `AdwClamp`, because only the scrollable one lets the view
    // through to the scrolled window: with a plain clamp GTK inserts a `GtkViewport`, the view's
    // adjustments are then throwaway ones nothing reads, and every `scroll_to_mark` — GTK's own
    // caret following included — writes to a dead adjustment while the viewport scrolls to the
    // focused widget instead (`GtkViewport:scroll-to-focus`, on by default), which is what put a
    // scrolled note back at the top on any focus change.
    //
    // In pixels, the unit `set_clamp` measures the editor in: libadwaita's default, sp, scales by
    // the text scale (`gtk-xft-dpi` over 96), which on macOS's 72 dpi took a quarter off the cap.
    let clamp = adw::ClampScrollable::builder()
        .child(view)
        .unit(adw::LengthUnit::Px)
        .build();

    let scroller = gtk::ScrolledWindow::builder()
        .hexpand(true)
        .vexpand(true)
        .child(&clamp)
        .build();
    let wheel = crate::widgets::smooth_wheel(&scroller);

    // How the column learns the editor's width. The view being the scrollable child, the
    // horizontal adjustment now reports the *column's* width rather than the scroller's, so
    // feeding it back into `set_clamp` would collapse the column to its floor and then go quiet.
    // GTK 4 has no signal for "my width changed" — `::size-allocate` is gone and `GtkWidget` has
    // no width property — and `GtkDrawingArea::resize` is the one public signal that fires on
    // every allocation, so a zero-sized one laid over the scroller is what reports it. It draws
    // nothing, takes no input and is invisible to assistive technology.
    let width = gtk::DrawingArea::builder()
        .can_target(false)
        .accessible_role(gtk::AccessibleRole::Presentation)
        .build();
    let overlay = gtk::Overlay::builder().child(&scroller).build();
    overlay.add_overlay(&width);

    Clamped {
        clamp,
        scroller,
        wheel,
        width,
        overlay,
    }
}

/// The tags a tab paints its own highlights with, from [`tags`].
struct Tags {
    occurrence_tag: gtk::TextTag,
    reveal_tag: gtk::TextTag,
    follow_tag: gtk::TextTag,
    find: Rc<Finder>,
}

/// Add the highlight tags to `buffer`'s table, lowest first.
fn tags(view: &sourceview5::View, buffer: &sourceview5::Buffer) -> Tags {
    let occurrence_tag = occurrence_tag(buffer);
    // After the muted hint and before the find bar's match tag, which is the order the three
    // paint in: see [`Tab::reveal_range`].
    let reveal_tag = gtk::TextTag::new(Some("reveal"));
    buffer.tag_table().add(&reveal_tag);
    matched(buffer, &reveal_tag);
    // No colour of its own: the word keeps whatever the style scheme paints it, and gains the
    // underline that says a Ctrl+click would land somewhere.
    let follow_tag = gtk::TextTag::new(Some("follow"));
    follow_tag.set_underline(pango::Underline::Single);
    buffer.tag_table().add(&follow_tag);
    // Last of the three. The query matches folded text too, as VS Code finds into folds, and
    // stepping to a match in a shut block opens it (`Tab::find_into_folds`).
    let find = Finder::new(view, buffer);
    Tags {
        occurrence_tag,
        reveal_tag,
        follow_tag,
        find,
    }
}

/// Install gutter icons and tooltips after tab construction, since
/// tooltips read the tab's stored diagnostics.
fn mark_tooltips(tab: &Rc<Tab>) {
    for (category, icon) in [
        (diagnostics::MARK_ERROR, "dialog-error-symbolic"),
        (diagnostics::MARK_WARNING, "dialog-warning-symbolic"),
    ] {
        let attributes = sourceview5::MarkAttributes::builder()
            .icon_name(icon)
            .build();
        attributes.connect_query_tooltip_text(glib::clone!(
            #[weak(rename_to = tab)]
            tab,
            #[upgrade_or_default]
            move |_, mark| {
                let line = tab.buffer.iter_at_mark(mark).line().max(0) as u32;
                diagnostics::messages_on(&tab.diagnostics(), line)
            }
        ));
        // Above the git change bars, which have no icon and nothing to say.
        tab.view.set_mark_attributes(category, &attributes, 2);
    }
}

/// Refresh column cap, sticky title and line messages after width or scroll changes. `width` is
/// [`Frame::width`].
fn follow_layout(tab: &Rc<Tab>, width: &gtk::DrawingArea) {
    // The column is a share of the editor's width, so the cap has to be recomputed whenever that
    // width changes: a window resize, a paned drag, the sidebar, a split, the minimap. One hook
    // covers all of them, because the overlaid area is allocated the width the text can take.
    width.connect_resize(glib::clone!(
        #[weak(rename_to = tab)]
        tab,
        move |_, _, _| {
            tab.set_clamp();
            tab.update_sticky();
        }
    ));

    // An end-of-line message is cut to the column it was laid in (`diagnostics::fit`), so a new
    // column width lays them again. The adjustment's page size is that width, the view being the
    // scrollable child. It is notified on every layout the view makes, a keystroke's included,
    // whatever the width did.
    let width = Cell::new(tab.scroller.hadjustment().page_size());
    tab.scroller
        .hadjustment()
        .connect_page_size_notify(glib::clone!(
            #[weak(rename_to = tab)]
            tab,
            move |adjustment| {
                if width.replace(adjustment.page_size()) != adjustment.page_size()
                    && !tab.diagnostics.messages().is_empty()
                {
                    let weak = Rc::downgrade(&tab);
                    tab.refit.call(move || {
                        if let Some(tab) = weak.upgrade() {
                            tab.paint_diagnostics();
                        }
                    });
                }
            }
        ));

    // What the top of the view is inside changes on every scroll, and the widget the title has
    // to line up with moves with the clamp, so the bar is recomputed rather than positioned once.
    tab.scroller
        .vadjustment()
        .connect_value_changed(glib::clone!(
            #[weak(rename_to = tab)]
            tab,
            move |_| tab.update_sticky()
        ));
}

/// What an edit and a caret move drive in the tab.
fn connect_buffer(tab: &Rc<Tab>) {
    // Weak throughout: the buffer, the controllers and the timeouts all live inside the tab, so a
    // strong capture here would be the cycle that kept every closed tab alive.
    tab.buffer.connect_changed(glib::clone!(
        #[weak(rename_to = tab)]
        tab,
        move |_| tab.on_changed()
    ));
    // Ahead of the edit, while the iters still say where the text it replaces was.
    tab.buffer.connect_insert_text(glib::clone!(
        #[weak(rename_to = tab)]
        tab,
        move |_, at, text| tab.shift_diagnostics(at, at, text)
    ));
    tab.buffer.connect_delete_range(glib::clone!(
        #[weak(rename_to = tab)]
        tab,
        move |_, from, to| tab.shift_diagnostics(from, to, "")
    ));
    tab.buffer.connect_cursor_position_notify(glib::clone!(
        #[weak(rename_to = tab)]
        tab,
        move |_| tab.on_cursor_moved()
    ));
    // `mark-set` rather than `notify::cursor-position`: a drag that ends where the caret already
    // was moves only the other end of the selection, and both ends make a selection anyway.
    tab.buffer.connect_mark_set(glib::clone!(
        #[weak(rename_to = tab)]
        tab,
        move |_, _, mark| {
            let moved = mark.name();
            if matches!(moved.as_deref(), Some("insert" | "selection_bound")) {
                // A caret move is the reader answering the jump that put the reveal up — by a
                // click, an arrow key or a keystroke — so it is what takes the reveal back down.
                tab.clear_reveal();
                tab.highlight_occurrences();
            }
        }
    ));
}

/// The view's own controllers: leaving it, a Ctrl+click, and the pointer moving over it.
fn connect_view(tab: &Rc<Tab>) {
    // Leaving the view is the other autosave trigger: switching tabs or windows mid-sentence
    // should not be the one edit that is lost. It is also where the document settles: the save
    // has just happened, and a provider that re-reads the vault on one is told now rather than
    // after every autosave.
    let focus = gtk::EventControllerFocus::new();
    focus.connect_leave(glib::clone!(
        #[weak(rename_to = tab)]
        tab,
        move |_| {
            tab.autosave_now();
            crate::lang::settle(&tab);
        }
    ));
    tab.view.add_controller(focus);

    // Claimed in the capture phase, before the view's own click and drag gestures see the press:
    // they would start a selection at it, which the release, once the jump has scrolled the
    // view, stretches from the destination to wherever the pointer then is.
    let click = gtk::GestureClick::builder()
        .propagation_phase(gtk::PropagationPhase::Capture)
        .build();
    click.connect_pressed(glib::clone!(
        #[weak(rename_to = tab)]
        tab,
        move |gesture, _, x, y| {
            if !gesture
                .current_event_state()
                .contains(crate::platform::PRIMARY_MODIFIER)
            {
                return;
            }
            // The caret goes where the pointer is first: Go to Definition asks about the caret,
            // and a Ctrl+click means "this one", not "wherever I last typed". Only a press on
            // the text: one on the gutter is the gutter's.
            let (bx, by) =
                tab.view
                    .window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
            let Some(iter) = crate::fold::iter_at_location(&tab.view, bx, by) else {
                return;
            };
            tab.buffer.place_cursor(&iter);
            gesture.set_state(gtk::EventSequenceState::Claimed);
            // The view's own press would have taken the keyboard.
            tab.view.grab_focus();
            tab.clear_follow();
            tab.on_follow.emit(&tab);
        }
    ));
    tab.view.add_controller(click);

    // The pointer and the underline only change when the answer does: `follow_hint` compares
    // what it is about to show with what is already showing, so an ordinary drag across the view
    // costs a lookup in the link table and nothing else.
    let motion = gtk::EventControllerMotion::new();
    motion.connect_motion(glib::clone!(
        #[weak(rename_to = tab)]
        tab,
        move |controller, x, y| {
            let ctrl = controller
                .current_event_state()
                .contains(crate::platform::PRIMARY_MODIFIER);
            tab.follow_hint(x, y, ctrl);
        }
    ));
    motion.connect_leave(glib::clone!(
        #[weak(rename_to = tab)]
        tab,
        move |_| tab.clear_follow()
    ));
    tab.view.add_controller(motion);

    // GTK brings the caret into view after a key as though the sticky title were not over the
    // top of the view, so the tab brings it again with the title in mind (`Tab::clear_title`):
    // after a move by a key, and after a press that typed. A page's move keeps the caret where it
    // was on screen, and a jump or the find bar places the caret where it means to, so neither is
    // touched.
    tab.view.connect_local(
        "move-cursor",
        true,
        glib::clone!(
            #[weak(rename_to = tab)]
            tab,
            #[upgrade_or]
            None,
            move |values| {
                let step = values[1].get::<gtk::MovementStep>().ok();
                if !matches!(
                    step,
                    Some(gtk::MovementStep::Pages | gtk::MovementStep::HorizontalPages)
                ) {
                    tab.clear_title();
                }
                None
            }
        ),
    );
    // Added after the key chain (`keys`), so GTK offers it each press first; it claims none.
    let typed = gtk::EventControllerKey::new();
    typed.set_propagation_phase(gtk::PropagationPhase::Capture);
    typed.connect_key_pressed(glib::clone!(
        #[weak(rename_to = tab)]
        tab,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, _, _, _| {
            // Once the press is handled, which edits and asks for the caret within it, and ahead
            // of the frame, so GTK's reveal is replaced before it is drawn.
            let (weak, edits) = (Rc::downgrade(&tab), tab.save.edits.get());
            glib::idle_add_local_full(glib::Priority::HIGH_IDLE, move || {
                if let Some(tab) = weak.upgrade()
                    && tab.save.edits.get() != edits
                {
                    tab.clear_title();
                }
                glib::ControlFlow::Break
            });
            glib::Propagation::Proceed
        }
    ));
    tab.view.add_controller(typed);
}

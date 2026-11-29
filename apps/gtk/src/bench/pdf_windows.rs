//! A followed link to a file another window shows, `ACCENT_BENCH_PDF=windows`: Follow Links into
//! Other Windows on and off (DESIGN.md, Preferences), through a real Ctrl+click on a note's link
//! to a PDF's page.

use super::git::xtest;
use super::*;

const PDF: &str = "windows-drill.pdf";
const NOTE: &str = "windows-drill.md";
/// The note, linking to the PDF's third page, and where in it the link is.
const TEXT: &str = "See [[windows-drill.pdf#page=3]] here.\n";
const LINK: i32 = 8;
const PAGES: usize = 4;

/// Write a PDF of [`PAGES`] pages and a note linking to its third page into the vault, and open
/// the PDF twice in a window of its own, as Open in New Window does, the newer window the more
/// recently active. With the preference on, a Ctrl+click on the note's link through XTEST, the
/// vault window in front, lands in the newer window; the preview's link to the second page, the
/// older window made the more recently active, lands in that one; off, the Ctrl+click opens the
/// PDF in the vault window; on again, the preview's link to the fourth page stays there, the
/// vault window having the PDF open itself. Each step prints the page every window's tab on the
/// PDF is on, the active window and GTK's order of the windows. Takes the files away again.
pub(super) fn bench_pdf_windows(app: &Rc<App>) {
    // The windows Open in New Window builds run the hooks too.
    if app.vault().is_none() {
        return;
    }
    let root = app.root();
    let made = write(&root.join(PDF))
        .map_err(anyhow::Error::from)
        .and_then(|()| std::fs::write(root.join(NOTE), TEXT).map_err(anyhow::Error::from));
    if let Err(e) = made {
        println!("bench pdf windows written=false {e}");
        return quit(app);
    }
    let app = app.clone();
    glib::spawn_future_local(async move {
        let path = app.root().join(PDF);
        let (Some(older), Some(newer)) = (apart(&app, &path).await, apart(&app, &path).await)
        else {
            return quit(&app);
        };
        let windows = [
            ("vault", app.clone()),
            ("older", older.clone()),
            ("newer", newer.clone()),
        ];
        let set = |on: bool| app.config.borrow_mut().follow_links_into_windows = on;
        set(true);
        app.open_path(NOTE);
        let note = until("pdf windows", "note", 10_000, || {
            app.active().filter(|tab| tab.rel() == NOTE)
        });
        let Some(tab) = note.await else {
            return quit(&app);
        };
        app.window.present();
        // The link table is filled by the analysis debounce, not by the open.
        glib::timeout_future(Duration::from_millis(1000)).await;
        step(&windows, &path, "start", "vault", None).await;
        ctrl_click(&app, &tab).await;
        step(&windows, &path, "on", "newer", Some(2)).await;
        older.window.present();
        glib::timeout_future(Duration::from_millis(300)).await;
        app.window.present();
        glib::timeout_future(Duration::from_millis(300)).await;
        // What the preview hands over for a click on its link.
        app.open_target(&format!("{PDF}#page=2"), true);
        step(&windows, &path, "preview", "older", Some(1)).await;
        set(false);
        app.window.present();
        glib::timeout_future(Duration::from_millis(300)).await;
        ctrl_click(&app, &tab).await;
        step(&windows, &path, "off", "vault", Some(2)).await;
        set(true);
        app.open_target(&format!("{PDF}#page=4"), true);
        step(&windows, &path, "here", "vault", Some(3)).await;
        quit(&app);
    });
}

/// `path` opened in a window of its own, once its pages are read.
async fn apart(app: &Rc<App>, path: &Path) -> Option<Rc<App>> {
    let shell = app.shell.upgrade()?;
    let gtk_app = app
        .window
        .application()
        .and_downcast::<adw::Application>()?;
    let apart = shell.open_apart(&gtk_app, path, Opened::Kept)?;
    let read = until("pdf windows", "apart", 10_000, || {
        page_of(&apart, path).is_some()
    });
    read.await.map(|()| apart)
}

/// Ctrl+click the note's link through XTEST, its window given the keyboard first.
async fn ctrl_click(app: &Rc<App>, tab: &Rc<Tab>) {
    let rect = tab.view.iter_location(&tab.buffer.iter_at_offset(LINK));
    let (x, y) = tab.view.buffer_to_window_coords(
        gtk::TextWindowType::Widget,
        rect.x() + 2,
        rect.y() + rect.height() / 2,
    );
    let at = graphene::Point::new(x as f32, y as f32);
    let at = tab.view.compute_point(&app.window, &at).unwrap_or(at);
    let (dx, dy) = app.window.surface_transform();
    let (x, y) = (f64::from(at.x()) + dx, f64::from(at.y()) + dy);
    xtest(&format!(
        "move {x:.0} {y:.0}; focus; keydown ctrl; down; up; keyup ctrl"
    ))
    .await;
}

/// Wait for window `to` to show the PDF's `page`, `None` for no tab on it, and be the active
/// window, then print what each window shows under `name`.
async fn step(
    windows: &[(&str, Rc<App>); 3],
    path: &Path,
    name: &str,
    to: &str,
    page: Option<usize>,
) {
    let Some((_, app)) = windows.iter().find(|(n, _)| *n == to) else {
        return;
    };
    let what = format!("{name} {to}");
    let landed = until("pdf windows", &what, 5_000, || {
        page_of(app, path) == page && app.window.is_active()
    });
    landed.await;
    let named = |window: &gtk::Window| {
        let found = windows
            .iter()
            .find(|(_, app)| app.window.upcast_ref::<gtk::Window>() == window);
        found.map_or("other", |(n, _)| *n)
    };
    let pages: Vec<String> = windows
        .iter()
        .map(|(n, app)| match page_of(app, path) {
            Some(page) => format!("{n}:{page}"),
            None => format!("{n}:-"),
        })
        .collect();
    let active = windows.iter().find(|(_, app)| app.window.is_active());
    let order = app
        .window
        .application()
        .map(|a| a.windows())
        .unwrap_or_default();
    let order: Vec<&str> = order.iter().map(named).collect();
    println!(
        "bench pdf windows {name} pages={} active={} order={}",
        pages.join(","),
        active.map_or("none", |(n, _)| *n),
        order.join(",")
    );
}

/// The page `app`'s tab on the PDF at `path` is on, once it has read it.
fn page_of(app: &App, path: &Path) -> Option<usize> {
    let doc = app.doc_for(&app.key_for(path))?;
    let pdf = doc.pdf().filter(|pdf| pdf.page_count() == PAGES)?;
    Some(pdf.current_page())
}

/// [`PAGES`] pages, each saying which it is.
fn write(path: &Path) -> Result<(), cairo::Error> {
    let surface = cairo::PdfSurface::new(595.0, 842.0, path)?;
    let cr = cairo::Context::new(&surface)?;
    cr.set_font_size(24.0);
    for page in 1..=PAGES {
        cr.move_to(60.0, 120.0);
        cr.show_text(&format!("Page {page}"))?;
        cr.show_page()?;
    }
    drop(cr);
    surface.finish();
    Ok(())
}

fn quit(app: &Rc<App>) {
    for rel in [PDF, NOTE] {
        let _ = std::fs::remove_file(app.root().join(rel));
    }
    bench_quit(app);
}

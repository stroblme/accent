//! Export and print the current model, including unsaved edits, through [`render`]
//! in file colours. PDF and print include all pages; PNG and SVG use the active page.
//! Both are drawn in slices of the main loop, stopped by the Stop beside their line, the line
//! counting a PDF's and a printout's pages.

use std::path::PathBuf;
use std::rc::Rc;

use accent_drawio::File;
use gtk::prelude::*;
use gtk::{gio, glib};

use super::DiagramTab;
use super::render::{self, Area, Pictures};
use crate::App;
use crate::export::Export;
use crate::work::Slices;

/// The name Export as … offers for `tab`, `None` for what a diagram is not exported as.
pub fn offered_name(tab: &DiagramTab, to: Export) -> Option<String> {
    let (key, file) = (tab.key(), tab.file());
    let page = render::page_name(&file, tab.page_index());
    match to {
        Export::Pdf => Some(render::export_name(&key, None, "pdf")),
        Export::Png => Some(render::export_name(&key, page, "png")),
        Export::Svg => Some(render::export_name(&key, page, "svg")),
        Export::Html => None,
    }
}

/// Export as … once the destination is chosen: drawn here, written to `dest` on a worker
/// through the atomic save, and a toast.
pub fn export_to(app: &Rc<App>, tab: &Rc<DiagramTab>, to: Export, dest: PathBuf) {
    let name = crate::export::dest_name(&dest);
    let (file, page) = (tab.file(), tab.page_index());
    let (web, files) = (tab.web_allowed(), tab.files());
    let done = format!("Exported {name}");
    app.busy_with(
        format!("Exporting {name}…"),
        format!("export {name}"),
        move |job| async move {
            if let Some(files) = &files {
                files.fetch(&file).await;
            }
            let pictures = Pictures {
                web,
                files: files.as_ref(),
            };
            let slices = job.slices();
            let told = |done, total| job.pages(done, total);
            let bytes = match to {
                Export::Pdf => render::pdf(&file, None, pictures, &slices, told).await,
                Export::Png => render::png(&file, page, pictures, None, &slices).await,
                Export::Svg => render::svg(&file, page, Area::Drawing, pictures, &slices).await,
                Export::Html => return Ok(None),
            }?;
            let write = move || accent_core::fs::write_bytes(&dest, &bytes, None);
            match crate::work::off_thread("export", write).await {
                Some(Ok(_)) => Ok(Some(done)),
                Some(Err(e)) => Err(e.to_string()),
                None => Err("the worker stopped".to_string()),
            }
        },
    );
}

/// Print…: every page through GTK's print dialog, each fitted to a sheet of the paper chosen.
/// The pages are drawn before the dialog opens, which then waits on the reader alone.
pub fn print(app: &Rc<App>, tab: &Rc<DiagramTab>) {
    let name = crate::doc::file_name(&tab.key()).to_string();
    let (file, window) = (tab.file(), app.window.clone());
    let (web, files) = (tab.web_allowed(), tab.files());
    let setup = crate::export::page_setup(&app.config.borrow());
    app.busy_with(
        format!("Printing {name}…"),
        format!("print {name}"),
        move |job| async move {
            if let Some(files) = &files {
                files.fetch(&file).await;
            }
            let pictures = Pictures {
                web,
                files: files.as_ref(),
            };
            let told = |done, total| job.pages(done, total);
            let op = operation(&file, pictures, &name, &setup, &job.slices(), told).await?;
            job.settle();
            // From an idle, as a note's print: the dialog runs a main loop of its own, and glib
            // aborts on a future polled inside another's poll.
            let ran = gio::GioFuture::new(&op, move |op, _, done| {
                let op = op.clone();
                glib::idle_add_local_once(move || {
                    done.resolve(op.run(gtk::PrintOperationAction::PrintDialog, Some(&window)))
                });
            })
            .await;
            ran.map(|_| None).map_err(|e| e.to_string())
        },
    );
}

/// Print one sheet per page on the paper `setup` says, aspect-preserving and centred within its
/// margins, the pages drawn in `slices` and `told` as [`render::sheets`] is. Match paper
/// orientation to each page.
pub async fn operation(
    file: &File,
    pictures: Pictures<'_>,
    name: &str,
    setup: &gtk::PageSetup,
    slices: &Slices,
    told: impl Fn(usize, usize),
) -> Result<gtk::PrintOperation, String> {
    let pages = Rc::new(render::sheets(file, pictures, slices, told).await?);
    let op = gtk::PrintOperation::new();
    op.set_job_name(name);
    op.set_n_pages(pages.len() as i32);
    op.set_default_page_setup(Some(setup));
    op.connect_request_page_setup(glib::clone!(
        #[strong]
        pages,
        move |_, _, i, setup| {
            if let Some(drawn) = pages.get(i as usize) {
                setup.set_orientation(match drawn.area.w > drawn.area.h {
                    true => gtk::PageOrientation::Landscape,
                    false => gtk::PageOrientation::Portrait,
                });
            }
        }
    ));
    op.connect_draw_page(move |_, context, i| {
        let Some(drawn) = pages.get(i as usize) else {
            return;
        };
        let cr = context.cairo_context();
        let (area, paper) = (
            (drawn.area.w, drawn.area.h),
            (context.width(), context.height()),
        );
        let (scale, dx, dy) = render::fit(area, paper);
        cr.translate(dx, dy);
        if let Err(e) = drawn.paint(&cr, scale) {
            tracing::warn!("diagram page {i} not printed: {e}");
        }
    });
    Ok(op)
}

//! The turned page's drill, `ACCENT_BENCH_PDF=turned`: on a page turned a quarter by `/Rotate`
//! and shown from a box whose corner is not 0 0, written into the vault first, through XTEST a drag
//! across its line of text selects that line, a stroke of the pen lands in the file under the
//! pointer that drew it, and a text typed where the Text tool was clicked is set there in the
//! file, each drawn there by pdfium. Takes the file away again.

use super::pdf::{opened, written};
use super::*;
use accent_core::pdf::{PdfDoc, Rect, Theme};

const NAME: &str = "turned-drill.pdf";

/// A page showing `[50 100 450 400]` of its space turned a quarter clockwise, its line of
/// Helvetica turned back the other way, so it reads upright as the page is shown.
fn turned_objects() -> Vec<String> {
    let content = "BT /F1 24 Tf 0 1 -1 0 250 150 Tm (Hello) Tj ET";
    vec![
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_string(),
        "<</Type/Page/Parent 2 0 R/MediaBox[50 100 450 400]/Rotate 90\
         /Resources<</Font<</F1 4 0 R>>>>/Contents 5 0 R>>"
            .to_string(),
        "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".to_string(),
        format!("<</Length {}>>stream\n{content}\nendstream", content.len()),
    ]
}

/// Whether pdfium draws anything but the paper within 2 points of `(x, y)` on the file's page.
fn inked(path: &std::path::Path, (x, y): (f32, f32)) -> bool {
    let image = PdfDoc::open(path).and_then(|d| d.render_page(0, 2.0, Theme::Plain));
    let Ok(image) = image else {
        return false;
    };
    let w = image.width as usize;
    let near = Rect::from_corners((x - 2.0, y - 2.0), (x + 2.0, y + 2.0));
    (image.data.as_chunks::<4>().0.iter().enumerate()).any(|(i, px)| {
        let at = ((i % w) as f32 / 2.0, (i / w) as f32 / 2.0);
        near.contains(at) && px[..3].iter().any(|&c| c < 200)
    })
}

pub(super) fn bench_pdf_turned(app: &Rc<App>) {
    let path = app.root().join(NAME);
    if let Err(e) = std::fs::write(&path, accent_pdf::fixtures::document_of(&turned_objects())) {
        println!("bench turned wrote=false {e}");
        return bench_quit(app);
    }
    let app = app.clone();
    glib::spawn_future_local(async move {
        let Some(pdf) = opened(&app, NAME).await else {
            println!("bench turned no_tab");
            return quit(&app, &path);
        };
        let view = pdf.views()[0].clone();
        let Some(reader) = view.downcast_ref::<pdfview::PdfView>().cloned() else {
            return quit(&app, &path);
        };
        pdf.set_zoom(pdfview::PdfZoom::Scale(1.0));
        glib::timeout_future(Duration::from_secs(1)).await;
        let (sx, sy) = app.window.surface_transform();
        // A point of the page as it is shown, on the screen, which is where XTEST aims.
        let on_screen = |(x, y): (f32, f32)| {
            let r = reader.widget_rect(0, &Rect::from_corners((x, y), (x, y)))?;
            let p = graphene::Point::new(r.x() as f32, r.y() as f32);
            let p = view.compute_point(&app.window, &p)?;
            Some((f64::from(p.x()) + sx, f64::from(p.y()) + sy))
        };
        let drag = |points: &[(f32, f32)]| -> String {
            let mut steps = Vec::new();
            for (i, &p) in points.iter().enumerate() {
                let Some((x, y)) = on_screen(p) else { continue };
                steps.push(format!("move {x:.0} {y:.0}; sleep 0.05"));
                if i == 0 {
                    steps.push("down".to_string());
                }
            }
            steps.push("up; sleep 0.3".to_string());
            steps.join("; ")
        };
        let near = |(x, y): (f32, f32), (u, v): (f32, f32)| (x - u).hypot(y - v) <= 1.5;

        // Across the line where pdfium sets it, from just before it to just past it.
        let line = PdfDoc::open(&path).and_then(|d| d.page_text(0)).ok();
        let line = line.and_then(|g| g.into_iter().map(|g| g.rect).reduce(Rect::union));
        let Some(line) = line else {
            println!("bench turned no_text");
            return quit(&app, &path);
        };
        let middle = (line.top + line.bottom) / 2.0;
        super::git::xtest(&drag(&[
            (line.left - 2.0, middle),
            ((line.left + line.right) / 2.0, middle),
            (line.right + 2.0, middle),
        ]))
        .await;
        let focus = view.upcast_ref();
        let selected = || pdf.selection_in(focus).filter(|s| !s.is_empty());
        let selected = until("turned", "selected", 5000, selected).await;
        println!("bench turned selected={:?}", selected.unwrap_or_default());

        let (from, to) = ((40.0, 40.0), (100.0, 90.0));
        app.pdf_mode(pdfview::Mode::Pen);
        glib::timeout_future(Duration::from_millis(500)).await;
        let along: Vec<(f32, f32)> = (0..=6)
            .map(|i| i as f32 / 6.0)
            .map(|t| (from.0 + t * (to.0 - from.0), from.1 + t * (to.1 - from.1)))
            .collect();
        super::git::xtest(&drag(&along)).await;
        pdf.flush();
        written(&app).await;
        let stroke = PdfDoc::open(&path).and_then(|d| d.inks(0)).ok();
        let ends = stroke.as_ref().and_then(|s| {
            let points = &s.first()?.points;
            Some((*points.first()?, *points.last()?))
        });
        let under = ends.is_some_and(|(a, b)| near(a, from) && near(b, to));
        let drawn = inked(&path, (70.0, 65.0)) && !inked(&path, (100.0, 40.0));
        println!("bench turned stroke under={under} drawn={drawn}");
        println!("bench turned stroke_ends {ends:?}");

        // A click opens a box with its left edge and its first line's middle on the click.
        let click = (150.0, 60.0);
        app.pdf_mode(pdfview::Mode::Text);
        glib::timeout_future(Duration::from_millis(500)).await;
        if let Some((x, y)) = on_screen(click) {
            let steps = format!("move {x:.0} {y:.0}; down; up; sleep 0.3; focus; type Hi");
            super::git::xtest(&steps).await;
            super::git::xtest("key ctrl+Return").await;
        }
        pdf.flush();
        written(&app).await;
        let typed = PdfDoc::open(&path).and_then(|d| d.texts(0)).ok();
        let bounds = typed.and_then(|t| Some(t.first()?.bounds));
        let middle = |b: Rect| ((b.left + b.right) / 2.0, (b.top + b.bottom) / 2.0);
        let under = bounds.is_some_and(|b| near((b.left, middle(b).1), click));
        let drawn = bounds.is_some_and(|b| inked(&path, middle(b)));
        println!("bench turned typed under={under} drawn={drawn}");
        println!("bench turned typed_bounds {bounds:?}");
        quit(&app, &path);
    });
}

fn quit(app: &Rc<App>, path: &std::path::Path) {
    let _ = std::fs::remove_file(path);
    bench_quit(app);
}

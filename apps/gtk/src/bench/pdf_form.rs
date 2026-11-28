//! The form drill, `ACCENT_BENCH_PDF=form`: `accent_pdf`'s fixture form written into the vault
//! as `form-drill.pdf`, the fields of its first page as the tab reads them, and through XTEST the
//! pointer over each with the tooltip a reader is shown, the page pictured as `form.png` under
//! `ACCENT_BENCH_SHOTS=<dir>`; then a check box ticked and a radio button picked by real clicks,
//! and the pick undone, each against the file; then a text field typed into, its editor over the
//! field at 100 % and 200 %, finished by a click away, left by Escape and undone, pictured as
//! `form-typing.png`; then a combo box's option picked and a list box's ticked from the list a
//! click opens, pictured as `form-choosing.png`, and the tick undone; then Tab through every
//! field in pdf.js's order, its ring pictured as `form-focus.png`, Space on the check box it
//! reaches, the form reset from the palette and by its push button, each undone, and Space after
//! Return in a text field, which pages. Last, on a page turned by `/Rotate` and shown from a box
//! whose corner is not 0 0, text fields turned a quarter, a half and three quarters, each one's
//! editor opened by a click where the field is drawn, turned with it and typed into, and a check
//! box ticked, pictured as `form-turned-typing.png` and `form-turned.png`. Takes the files away
//! again.

use super::pdf::{opened, written};
use super::*;
use accent_core::pdf::{FieldKind, FormField};

/// What a field is, in a word.
fn kind_of(field: &FormField) -> &'static str {
    match &field.kind {
        FieldKind::Text { password: true, .. } => "password",
        FieldKind::Text { comb: true, .. } => "comb",
        FieldKind::Text {
            multiline: true, ..
        } => "multiline",
        FieldKind::Text { .. } => "text",
        FieldKind::Check { .. } => "check",
        FieldKind::Radio { .. } => "radio",
        FieldKind::Choice { combo: true, .. } => "combo",
        FieldKind::Choice { .. } => "list",
        FieldKind::Button => "button",
        FieldKind::Signature => "signature",
    }
}

const NAME: &str = "form-drill.pdf";

/// The page `view` is in as it is on screen, an editor over it included, as `name` under
/// `ACCENT_BENCH_SHOTS`.
fn shot(view: &gtk::Widget, name: &str) {
    let Ok(dir) = std::env::var("ACCENT_BENCH_SHOTS") else {
        return;
    };
    if let Some(overlay) = view.parent().and_then(|scroller| scroller.parent()) {
        super::diagram::shoot(&overlay, &std::path::Path::new(&dir).join(name));
    }
}

pub(super) fn bench_pdf_form(app: &Rc<App>) {
    let path = app.root().join(NAME);
    if let Err(e) = std::fs::write(&path, accent_pdf::fixtures::form_document()) {
        println!("bench form wrote=false {e}");
        return bench_quit(app);
    }
    let app = app.clone();
    glib::spawn_future_local(async move {
        let Some(pdf) = opened(&app, NAME).await else {
            println!("bench form no_tab");
            return quit(&app, &path);
        };
        let view = pdf.views()[0].clone();
        let Some(reader) = view.downcast_ref::<pdfview::PdfView>().cloned() else {
            return quit(&app, &path);
        };
        let mut fields = None;
        for _ in 0..100 {
            fields = pdf.fields_heard(0);
            if fields.is_some() {
                break;
            }
            glib::timeout_future(Duration::from_millis(100)).await;
        }
        let Some(fields) = fields else {
            println!("bench form no_fields");
            return quit(&app, &path);
        };
        let kinds: Vec<String> = (fields.iter())
            .map(|f| match f.read_only {
                true => format!("{}:{}(read-only)", f.name, kind_of(f)),
                false => format!("{}:{}", f.name, kind_of(f)),
            })
            .collect();
        println!(
            "bench form fields page=0 count={} {}",
            fields.len(),
            kinds.join(" ")
        );

        let (sx, sy) = app.window.surface_transform();
        // The middle of a field in the view, and that point on the screen, which is where XTEST
        // aims.
        let middle = |f: &FormField| {
            let r = reader.widget_rect(0, &f.rect)?;
            Some((
                f64::from(r.x()) + f64::from(r.width()) / 2.0,
                f64::from(r.y()) + f64::from(r.height()) / 2.0,
            ))
        };
        let on_screen = |(x, y): (f64, f64)| {
            let p = graphene::Point::new(x as f32, y as f32);
            let p = view.compute_point(&app.window, &p).unwrap_or(p);
            (f64::from(p.x()) + sx, f64::from(p.y()) + sy)
        };
        super::git::xtest("focus").await;
        let mut cursors = Vec::new();
        for f in &fields {
            let Some(at) = middle(f) else { continue };
            let (x, y) = on_screen(at);
            super::git::xtest(&format!("move {x:.0} {y:.0}; sleep 0.1")).await;
            let cursor = reader.cursor().and_then(|c| c.name()).unwrap_or_default();
            cursors.push(format!("{}={cursor}", f.name));
        }
        println!("bench form cursor {}", cursors.join(" "));
        let tips: Vec<String> = (fields.iter())
            .filter_map(|f| Some((f, middle(f)?)))
            .filter_map(|(f, (x, y))| Some(format!("{}={:?}", f.name, pdf.field_tip_at(x, y)?)))
            .collect();
        println!("bench form tips {}", tips.join(" "));
        shot(&view, "form.png");

        let click = async |f: &FormField| {
            if let Some((x, y)) = middle(f).map(on_screen) {
                super::git::xtest(&format!("move {x:.0} {y:.0}; down; up; sleep 0.3")).await;
            }
        };
        let save = async || {
            pdf.flush();
            written(&app).await;
        };
        let named = |name: &str| fields.iter().find(|f| f.name == name).cloned();
        let (Some(agree), Some(small)) = (named("agree"), named("size")) else {
            println!("bench form unnamed");
            return quit(&app, &path);
        };
        click(&agree).await;
        save().await;
        println!("bench form ticked {}", filed(&path));
        click(&small).await;
        click(&small).await;
        save().await;
        println!("bench form picked {}", filed(&path));
        let undo = async || {
            let _ = WidgetExt::activate_action(&app.window, "win.pdf-undo", None);
            save().await;
        };
        undo().await;
        println!("bench form undone {}", filed(&path));

        let Some(name) = named("name") else {
            return quit(&app, &path);
        };
        let overlay = view.parent().and_then(|scroller| scroller.parent());
        // Where the editor stands against the field it is over, both in the overlay's
        // coordinates, and the size its text is at in points.
        let editing = || {
            let Some((at, px, focus)) = pdf.filling_at() else {
                return "closed".to_string();
            };
            let (r, overlay) = (reader.widget_rect(0, &name.rect), overlay.as_ref());
            let over = r.zip(overlay).and_then(|(r, overlay)| {
                let p = graphene::Point::new(r.x() as f32, r.y() as f32);
                let p = view.compute_point(overlay, &p)?;
                let near = |a: f64, b: f32| (a - f64::from(b)).abs() <= 1.0;
                Some(
                    near(at.x, p.x())
                        && near(at.y, p.y())
                        && near(at.w, r.width() as f32)
                        && near(at.h, r.height() as f32),
                )
            });
            let size = px / f64::from(reader.pixels_per_point());
            format!("open over={over:?} size={size:.1} focus={focus}")
        };
        let away = || {
            let p = accent_core::pdf::Rect::from_corners((350.0, 150.0), (351.0, 151.0));
            let r = reader.widget_rect(0, &p)?;
            Some(on_screen((f64::from(r.x()), f64::from(r.y()))))
        };
        click(&name).await;
        println!("bench form editing {}", editing());
        super::git::xtest("key End; key space; type Lovelace").await;
        shot(&view, "form-typing.png");
        if let Some((x, y)) = away() {
            super::git::xtest(&format!("move {x:.0} {y:.0}; down; up; sleep 0.3")).await;
        }
        save().await;
        println!("bench form typed {} {}", editing(), filed(&path));
        pdf.set_zoom(pdfview::PdfZoom::Scale(2.0));
        glib::timeout_future(Duration::from_secs(1)).await;
        click(&name).await;
        println!("bench form zoomed {}", editing());
        super::git::xtest("type x; key Escape").await;
        save().await;
        println!("bench form escaped {} {}", editing(), filed(&path));
        undo().await;
        println!("bench form typed_undone {}", filed(&path));

        pdf.set_zoom(pdfview::PdfZoom::Scale(1.0));
        glib::timeout_future(Duration::from_secs(1)).await;
        let (Some(country), Some(fruit)) = (named("country"), named("fruit")) else {
            return quit(&app, &path);
        };
        // The list opens on a real click; its rows are activated as a click on one would.
        let listed = async |f: &FormField| {
            click(f).await;
            let popover = pdf.choosing();
            let rows = popover
                .as_ref()
                .map(|p| rows(p.upcast_ref()))
                .unwrap_or_default();
            (popover, rows)
        };
        let (popover, options) = listed(&country).await;
        println!(
            "bench form choosing open={} rows={}",
            popover.as_ref().is_some_and(|p| p.is_visible()),
            options.len()
        );
        shot(&view, "form-choosing.png");
        if let Some(italy) = options.get(2) {
            italy.activate();
        }
        save().await;
        println!(
            "bench form chose open={} {}",
            pdf.choosing().is_some(),
            filed(&path)
        );
        let (popover, options) = listed(&fruit).await;
        if let Some(banana) = options.get(1) {
            banana.activate();
        }
        if let Some(popover) = popover {
            popover.popdown();
        }
        save().await;
        println!("bench form ticked_list {}", filed(&path));
        undo().await;
        println!("bench form list_undone {}", filed(&path));

        // Into the page with nothing under the press, then Tab from the page's first field.
        if let Some((x, y)) = away() {
            super::git::xtest(&format!("move {x:.0} {y:.0}; down; up; sleep 0.3")).await;
        }
        let mut tabbed = Vec::new();
        let tab_on = async |n: usize, tabbed: &mut Vec<String>| {
            for _ in 0..n {
                super::git::xtest("key Tab; sleep 0.2").await;
                tabbed.push(pdf.focused_field().unwrap_or_else(|| "-".to_string()));
            }
        };
        tab_on(4, &mut tabbed).await;
        shot(&view, "form-focus.png");
        super::git::xtest("key space").await;
        save().await;
        println!("bench form spaced {}", filed(&path));
        tab_on(9, &mut tabbed).await;
        println!("bench form tabbed {}", tabbed.join(" "));
        let _ = WidgetExt::activate_action(&app.window, "win.pdf-reset-form", None);
        save().await;
        println!("bench form reset {}", filed(&path));
        undo().await;
        println!("bench form reset_undone {}", filed(&path));
        if let Some(button) = named("reset") {
            pdf.goto_page(0);
            glib::timeout_future(Duration::from_millis(500)).await;
            click(&button).await;
        }
        save().await;
        println!("bench form pressed {}", filed(&path));
        undo().await;
        println!("bench form pressed_undone {}", filed(&path));
        // Return closes a text field's editor, and Space after it pages: the field takes no more.
        click(&name).await;
        super::git::xtest("key Return; sleep 0.3; key space; sleep 0.3").await;
        println!("bench form returned {}", editing());
        turned(&app).await;
        quit(&app, &path);
    });
}

/// A page turned a quarter clockwise by `/Rotate` and shown from the box `[50 100 450 400]`,
/// whose corner is not 0 0: a text field, a check box whose on-state draws a red cross, and two
/// text fields turned by their own `/MK /R`, which with the page's turn turns `up` three quarters
/// and `flipped` a half.
fn turned_objects() -> Vec<String> {
    let stream = |content: &str| {
        let length = content.len();
        format!(
            "<</Type/XObject/Subtype/Form/BBox[0 0 16 16]/Length {length}>>stream\n{content}\nendstream"
        )
    };
    let text = |name: &str, rest: &str| {
        format!(
            "<</Type/Annot/Subtype/Widget/F 4/P 4 0 R/FT/Tx/T({name})/DA(/Helv 12 Tf 0 g){rest}>>"
        )
    };
    vec![
        "<</Type/Catalog/Pages 2 0 R/AcroForm 3 0 R>>".to_string(),
        "<</Type/Pages/Kids[4 0 R]/Count 1>>".to_string(),
        "<</Fields[5 0 R 6 0 R 10 0 R 11 0 R]/DA(/Helv 0 Tf 0 g)/DR<</Font<</Helv 7 0 R>>>>>>"
            .to_string(),
        "<</Type/Page/Parent 2 0 R/MediaBox[50 100 450 400]/Rotate 90\
         /Annots[5 0 R 6 0 R 10 0 R 11 0 R]>>"
            .to_string(),
        text("turned", "/Rect[60 300 300 330]"),
        "<</Type/Annot/Subtype/Widget/F 4/P 4 0 R/FT/Btn/T(tick)/V/Off/AS/Off\
         /Rect[340 300 356 316]/AP<</N<</Yes 8 0 R/Off 9 0 R>>>>>>"
            .to_string(),
        "<</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding/WinAnsiEncoding>>".to_string(),
        stream("1 0 0 RG 2 w 2 2 m 14 14 l 2 14 m 14 2 l S"),
        stream(""),
        text("up", "/Rect[60 160 300 190]/MK<</R 180>>"),
        text("flipped", "/Rect[310 120 340 280]/MK<</R 270>>"),
    ]
}

/// The form drill's last part, on the page of [`turned_objects`]: each text field's editor opened
/// by a real click where the page shows the field, turned with it and over its box, typed into and
/// filled by Return, and the check box ticked by a click where it is drawn, each against the file,
/// pictured as `form-turned-typing.png` while typing into the first and as `form-turned.png` filled
/// in. Takes the file away again.
async fn turned(app: &Rc<App>) {
    let rel = "form-turned.pdf";
    let path = app.root().join(rel);
    let file = accent_pdf::fixtures::document_of(&turned_objects());
    if let Err(e) = std::fs::write(&path, file) {
        return println!("bench form turned wrote=false {e}");
    }
    let Some(pdf) = opened(app, rel).await else {
        return println!("bench form turned no_tab");
    };
    let view = pdf.views()[0].clone();
    let Some(reader) = view.downcast_ref::<pdfview::PdfView>().cloned() else {
        return;
    };
    // The whole page on the screen, its check box included.
    pdf.set_zoom(pdfview::PdfZoom::Scale(1.0));
    let Some(fields) = until("form", "turned fields", 10_000, || pdf.fields_heard(0)).await else {
        return println!("bench form turned no_fields");
    };
    let (sx, sy) = app.window.surface_transform();
    let click = async |f: &FormField| {
        let Some(r) = reader.widget_rect(0, &f.rect) else {
            return;
        };
        let (x, y) = (r.x() + r.width() / 2, r.y() + r.height() / 2);
        let p = graphene::Point::new(x as f32, y as f32);
        let p = view.compute_point(&app.window, &p).unwrap_or(p);
        let (x, y) = (f64::from(p.x()) + sx, f64::from(p.y()) + sy);
        super::git::xtest(&format!("move {x:.0} {y:.0}; down; up; sleep 0.3")).await;
    };
    let save = async || {
        pdf.flush();
        written(app).await;
    };
    // The editor as it is shown against the field's box, both in the overlay's coordinates.
    let overlay = view.parent().and_then(|scroller| scroller.parent());
    let over = |f: &FormField| {
        let ((at, _, focus), r) = pdf.filling_at().zip(reader.widget_rect(0, &f.rect))?;
        let p = graphene::Point::new(r.x() as f32, r.y() as f32);
        let p = view.compute_point(overlay.as_ref()?, &p)?;
        let near = |a: f64, b: f32| (a - f64::from(b)).abs() <= 1.0;
        let w = (r.width() as f32, r.height() as f32);
        let over = near(at.x, p.x()) && near(at.y, p.y()) && near(at.w, w.0) && near(at.h, w.1);
        Some((over, focus))
    };
    let text = |f: &&FormField| matches!(f.kind, FieldKind::Text { .. });
    for f in fields.iter().filter(text) {
        click(f).await;
        let over = over(f);
        super::git::xtest(&format!("type {}", f.name)).await;
        if f.name == "turned" {
            shot(&view, "form-turned-typing.png");
        }
        super::git::xtest("key Return").await;
        let r = f.rect;
        println!(
            "bench form turned {} turn={} rect={:.0},{:.0},{:.0},{:.0} over={over:?}",
            f.name, f.turn, r.left, r.top, r.right, r.bottom
        );
    }
    save().await;
    println!("bench form turned typed {}", filed(&path));
    if let Some(tick) = fields.iter().find(|f| f.name == "tick") {
        click(tick).await;
    }
    save().await;
    println!("bench form turned ticked {}", filed(&path));
    shot(&view, "form-turned.png");
    let _ = std::fs::remove_file(&path);
}

/// The check boxes, radio buttons and text fields of the first page of `path` as its file says
/// them, in `/Annots` order: `name=value`.
fn filed(path: &std::path::Path) -> String {
    let Ok(doc) = accent_core::pdf::PdfDoc::open(path) else {
        return "unreadable".to_string();
    };
    let fields = doc.fields(0).unwrap_or_default();
    let said: Vec<String> = (fields.iter())
        .filter_map(|f| {
            let value = match &f.kind {
                FieldKind::Check { checked, .. } => checked.to_string(),
                FieldKind::Radio { checked, .. } => checked.to_string(),
                FieldKind::Text { value, .. } if !value.is_empty() => format!("{value:?}"),
                FieldKind::Choice { picked, .. } => format!("[{}]", picked.join(",")),
                _ => return None,
            };
            Some(format!("{}={value}", f.name))
        })
        .collect();
    said.join(" ")
}

/// The rows of the list `under` holds.
fn rows(under: &gtk::Widget) -> Vec<gtk::ListBoxRow> {
    if let Some(list) = under.downcast_ref::<gtk::ListBox>() {
        let rows = (0..).map_while(|i| list.row_at_index(i));
        return rows.collect();
    }
    let mut child = under.first_child();
    while let Some(c) = child {
        let found = rows(&c);
        if !found.is_empty() {
            return found;
        }
        child = c.next_sibling();
    }
    Vec::new()
}

fn quit(app: &Rc<App>, path: &std::path::Path) {
    let _ = std::fs::remove_file(path);
    bench_quit(app);
}

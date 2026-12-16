//! The Select tool's drill, `ACCENT_BENCH_PDF=select:<rel>[,<n>]`: on the first page, two lines,
//! a rectangle and a text of ours written into the file first, then through XTEST a lasso, a
//! move by a line lying along the box's edge and its Undo, a press wobbling within a click's few
//! pixels, a move held at the view's bottom edge, which scrolls on and carries them onto the next
//! page, and the same with Ctrl for copies, each undone, a Ctrl+drag's copies and a Shift+drag
//! along one axis, each undone, a copy pasted a step off it with its PNG and SVG for other
//! applications, lassos drawn from a stroke not held, with and without Ctrl, a pick and a
//! delete, Ctrl+click, a cut pasted in place, text pasted as a text of ours and into a Text box,
//! a click away and Escape, a group stretched by its corner, a duplicate and the arrows, the
//! lines and the text recoloured through the ring's Colour and through the
//! palette's Recolour Selection, each against the file. Pictures of the lasso, the group and the
//! Colour swatches, light and dark, go to `$TMPDIR`. Then a line drawn with Shift keeps to 45°,
//! `Ctrl+A` holds all four, which `Delete` takes off and Undo puts back, and so does Select All
//! Drawings from the palette on a tab of its own read without a tool in hand, and last another
//! editor's stroke, in a file of its own beside it, is left out by `Ctrl+A`, recoloured and drawn
//! again as ours. With `,<n>`, `n` strokes down the page's left edge first, and how long the
//! render thread takes to move and delete them all. Writes the files.

use super::pdf::{opened, written};
use super::*;
use accent_core::pdf::{self, Rect};

/// Two lines on the left, a rectangle on the right and a text under them, in page points.
const LEFT: [f32; 2] = [200.0, 260.0];
const RECT: (f32, f32, f32, f32) = (350.0, 200.0, 450.0, 280.0);
const TEXT: (f32, f32) = (100.0, 330.0);

/// The strokes and texts of `path`'s first page, each as where its box begins, sorted.
fn filed(path: &std::path::Path) -> Vec<(i32, i32)> {
    filed_on(path, 0)
}

/// [`filed`] for page `page`.
fn filed_on(path: &std::path::Path, page: usize) -> Vec<(i32, i32)> {
    let Ok(doc) = pdf::PdfDoc::open(path) else {
        return Vec::new();
    };
    let inks = doc
        .inks(page)
        .unwrap_or_default()
        .into_iter()
        .map(|i| i.bounds);
    let texts = doc
        .texts(page)
        .unwrap_or_default()
        .into_iter()
        .map(|t| t.bounds);
    let mut out: Vec<(i32, i32)> = (inks.chain(texts))
        .map(|b| (b.left.round() as i32, b.top.round() as i32))
        .collect();
    out.sort();
    out
}

/// Where each stroke and text of `path`'s first page begins and its colour, strokes first, each in
/// its `/Annots` order.
fn coloured(path: &std::path::Path) -> Vec<((i32, i32), [u8; 3])> {
    let Ok(doc) = pdf::PdfDoc::open(path) else {
        return Vec::new();
    };
    let corner = |b: Rect| (b.left.round() as i32, b.top.round() as i32);
    let inks = doc.inks(0).unwrap_or_default().into_iter();
    let inks = inks.map(|i| {
        (
            corner(i.bounds),
            [i.style.rgba[0], i.style.rgba[1], i.style.rgba[2]],
        )
    });
    let texts = doc.texts(0).unwrap_or_default().into_iter();
    let texts = texts.map(|t| (corner(t.bounds), t.typed.style.rgb));
    inks.chain(texts).collect()
}

/// The two lines, the rectangle and the text, written into `path`'s first page.
fn draw(path: &std::path::Path) -> anyhow::Result<()> {
    let mut doc = pdf::PdfDoc::open(path)?;
    let style = pdf::InkStyle {
        width: 2.0,
        rgba: [30, 30, 160, 255],
        multiply: false,
    };
    for y in LEFT {
        let line = pdf::Shape::Line {
            a: (100.0, y),
            b: (200.0, y),
        };
        doc.add_shape(0, line, style)?;
    }
    let (l, t, r, b) = RECT;
    doc.add_shape(
        0,
        pdf::Shape::Rect(Rect::from_corners((l, t), (r, b))),
        style,
    )?;
    let red = pdf::TextStyle {
        size: 14.0,
        rgb: [200, 0, 0],
    };
    doc.add_text(0, TEXT, "Hello", red)?;
    doc.save_to(path, None)?;
    Ok(())
}

pub(super) fn bench_pdf_select(app: &Rc<App>, arg: &str) {
    let mut parts = arg.split(',');
    let rel = parts.next().unwrap_or_default().to_string();
    let fill: usize = parts.next().and_then(|n| n.parse().ok()).unwrap_or(0);
    let app = app.clone();
    glib::spawn_future_local(async move {
        let path = app.root().join(&rel);
        if let Err(e) = draw(&path) {
            println!("bench select draw_failed {e:#}");
            return bench_quit(&app);
        }
        let Some(pdf) = opened(&app, &rel).await else {
            println!("bench select no_tab");
            return bench_quit(&app);
        };
        pdf.goto_page(0);
        let view = pdf.views()[0].clone();
        let Some(reader) = view.downcast_ref::<pdfview::PdfView>().cloned() else {
            return bench_quit(&app);
        };
        app.pdf_mode(pdfview::Mode::Select);
        glib::timeout_future(Duration::from_secs(2)).await;
        let (sx, sy) = app.window.surface_transform();
        // A point of the first page on the screen, which is where XTEST aims.
        let at = |(x, y): (f32, f32)| {
            let r = reader.widget_rect(0, &Rect::from_corners((x, y), (x, y)))?;
            let p = graphene::Point::new(r.x() as f32, r.y() as f32);
            let p = view.compute_point(&app.window, &p).unwrap_or(p);
            Some((f64::from(p.x()) + sx, f64::from(p.y()) + sy))
        };
        let to =
            |p: (f32, f32)| at(p).map_or(String::new(), |(x, y)| format!("move {x:.0} {y:.0}"));
        let click = |p: (f32, f32)| format!("{}; down; up; sleep 0.2", to(p));
        let lasso = |corners: [(f32, f32); 4], up: bool| {
            let mut steps = vec![to(corners[0]), "down".to_string()];
            for k in 0..40 {
                let (a, b) = (corners[k / 10], corners[(k / 10 + 1) % 4]);
                let t = (k % 10 + 1) as f32 / 10.0;
                steps.push(to((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)));
                steps.push("sleep 0.01".to_string());
            }
            if up {
                steps.push("up".to_string());
            }
            steps.join("; ")
        };
        let picked = || reader.picked_box().map_or(0, |(_, _, n)| n);
        let save = async || {
            pdf.flush();
            written(&app).await;
        };
        let undo = async |redo: bool| {
            let action = if redo { "win.pdf-redo" } else { "win.pdf-undo" };
            let _ = WidgetExt::activate_action(&app.window, action, None);
            save().await;
        };
        let drawn = filed(&path);
        println!("bench select drawn {drawn:?} {}", pdf.ring().state());

        // A lasso round the two lines, pictured before it is let go.
        let round_left = [(80.0, 180.0), (220.0, 180.0), (220.0, 280.0), (80.0, 280.0)];
        super::git::xtest(&lasso(round_left, false)).await;
        picture(&view, "select-lasso.png");
        super::git::xtest("up").await;
        println!(
            "bench select lassoed picked={} {}",
            picked(),
            pdf.ring().state()
        );
        picture(&view, "select-picked.png");

        // Dragged by one of them, both go down 40 px; one Undo puts both back. The first lies
        // along the box's top edge, which gives way to it away from the edge's middle knob.
        if let Some((x, y)) = at((120.0, LEFT[0])) {
            let steps = format!(
                "move {x:.0} {y:.0}; down; sleep 0.1; move {x:.0} {:.0}; sleep 0.1; \
                 move {x:.0} {:.0}; sleep 0.1; up",
                y + 20.0,
                y + 40.0
            );
            super::git::xtest(&steps).await;
        }
        save().await;
        let moved = filed(&path);
        let changed = moved.iter().filter(|p| !drawn.contains(p)).count();
        let others = [drawn[2], drawn[3]].iter().all(|p| moved.contains(p));
        let landed: Vec<&(i32, i32)> = moved.iter().filter(|p| !drawn.contains(p)).collect();
        println!("bench select moved={changed} others_same={others} to={landed:?}");
        undo(false).await;
        println!("bench select undone one_step={}", filed(&path) == drawn);

        // A press on them that wobbles within a click's few pixels shows nothing moved, one past
        // them does, and back where it began it lets go of nothing moved.
        super::git::xtest(&lasso(round_left, true)).await;
        let shown = || reader.picked_matrix().map(|m| (m[4].round(), m[5].round()));
        if let Some((x, y)) = at((120.0, LEFT[0])) {
            let still = Some((0.0, 0.0));
            let step = async |dy: f64| {
                let steps = format!("move {x:.0} {:.0}; sleep 0.1", y + dy);
                super::git::xtest(&steps).await;
                shown()
            };
            super::git::xtest(&format!("move {x:.0} {y:.0}; down; sleep 0.1")).await;
            let wobbled = step(2.0).await == still;
            let moved = step(12.0).await != still;
            let back = step(0.0).await == still;
            super::git::xtest("up").await;
            save().await;
            let unmoved = filed(&path) == drawn;
            println!(
                "bench select wobble still={wobbled} moved={moved} back={back} unmoved={unmoved}"
            );
        }

        // Dragged to the view's bottom edge and held there, they scroll the view on with them,
        // staying under the pointer, and once it is over the next page they go onto it: let go
        // there, they land on its paper as a cut and a paste would put them, and one Undo puts
        // them back in their place. With Ctrl their copies land there and they stay.
        let screen = |(wx, wy): (f64, f64)| {
            let p = graphene::Point::new(wx as f32, wy as f32);
            let p = view.compute_point(&app.window, &p)?;
            Some((f64::from(p.x()) + sx, f64::from(p.y()) + sy))
        };
        let pressed =
            reader.widget_rect(0, &Rect::from_corners((120.0, LEFT[0]), (120.0, LEFT[0])));
        let (wx, wy) = (
            pressed.map_or(0.0, |r| f64::from(r.x())),
            f64::from(reader.height()) - 4.0,
        );
        for ctrl in [false, true] {
            super::git::xtest(&lasso(round_left, true)).await;
            // Without Ctrl by the lower line, let go as soon as the pointer is past the break,
            // where the line above it would still hang over the gap but lands on the paper; with
            // Ctrl by the upper one, well past it, the line pressed under the pointer.
            let line = if ctrl { LEFT[0] } else { LEFT[1] };
            let (Some((x, y)), Some((ex, ey))) = (at((120.0, line)), screen((wx, wy))) else {
                break;
            };
            let key = if ctrl { "keydown ctrl; " } else { "" };
            let steps = format!(
                "{key}move {x:.0} {y:.0}; down; sleep 0.1; move {x:.0} {:.0}; sleep 0.1; \
                 move {ex:.0} {ey:.0}",
                y + 20.0
            );
            super::git::xtest(&steps).await;
            // Held at the edge until the pointer is over the next page; with Ctrl a little longer,
            // then a little up from the edge, which stops the scroll.
            for _ in 0..200 {
                if reader.picked_onto().is_some_and(|onto| onto > 0) {
                    break;
                }
                glib::timeout_future(Duration::from_millis(20)).await;
            }
            let pointer = match ctrl {
                true => {
                    glib::timeout_future(Duration::from_millis(300)).await;
                    super::git::xtest(&format!("move {ex:.0} {:.0}; sleep 0.3", ey - 40.0)).await;
                    wy - 40.0
                }
                false => wy,
            };
            let onto = reader.picked_onto().unwrap_or(0);
            // Where the press point is now against the pointer, on the page the pointer is over.
            let under = reader.page_point(wx, pointer);
            let made = reader.picked_matrix().unwrap_or(pdf::IDENTITY);
            let (mx, my) = pdf::apply(made, (120.0, line));
            let followed = under.is_some_and(|(page, px, py)| {
                page == onto && (mx - px).abs() < 1.0 && (my - py).abs() < 1.0
            });
            let up = if ctrl { "up; keyup ctrl" } else { "up" };
            super::git::xtest(up).await;
            save().await;
            // Held on that page where the file has them, the first line's corner the box's, and
            // the box on its paper.
            let held = reader.picked_box();
            let there = filed_on(&path, onto);
            let landed = held.is_some_and(|(page, b, n)| {
                let corner = (b.left.round() as i32, b.top.round() as i32);
                let near =
                    |&(l, t): &(i32, i32)| (l - corner.0).abs() <= 1 && (t - corner.1).abs() <= 1;
                page == onto && n == 2 && there.len() == 2 && there.first().is_some_and(near)
            });
            let on_paper = held
                .zip(pdf.page_size(onto))
                .is_some_and(|((_, b, _), (w, h))| {
                    b.left >= -0.5 && b.top >= -0.5 && b.right <= w + 0.5 && b.bottom <= h + 0.5
                });
            let left = filed(&path);
            let stayed = match ctrl {
                true => left == drawn,
                false => left == drawn[2..],
            };
            let name = if ctrl { "carry_copied" } else { "carried" };
            let follow = match ctrl {
                true => format!("followed={followed}"),
                false => format!("clamped={}", !followed),
            };
            println!(
                "bench select {name} onto={onto} {follow} landed={landed} on_paper={on_paper} \
                 stayed={stayed} scale={:.2}",
                reader.pixels_per_point()
            );
            undo(false).await;
            let undone = filed(&path) == drawn && filed_on(&path, onto).is_empty();
            println!("bench select {name}_undone {undone}");
            pdf.goto_page(0);
            glib::timeout_future(Duration::from_millis(300)).await;
        }

        // Dragged 40 px down by one of them with Ctrl, both are copied there and stay where they
        // were, and one Undo takes the copies back; with Shift, a drag 60 px across and 15 down
        // from between them moves them across alone.
        let drag_by = |key: &str, from: (f32, f32), dx: f64, dy: f64| {
            let (x, y) = at(from)?;
            Some(format!(
                "keydown {key}; move {x:.0} {y:.0}; down; sleep 0.1; move {:.0} {:.0}; \
                 sleep 0.1; move {:.0} {:.0}; sleep 0.1; up; keyup {key}",
                x + dx / 2.0,
                y + dy / 2.0,
                x + dx,
                y + dy
            ))
        };
        super::git::xtest(&lasso(round_left, true)).await;
        let on_line = (150.0, LEFT[0]);
        super::git::xtest(&drag_by("ctrl", on_line, 0.0, 40.0).unwrap_or_default()).await;
        save().await;
        let copied = filed(&path);
        let kept = drawn.iter().all(|p| copied.contains(p));
        println!(
            "bench select ctrl_dragged +{} originals_kept={kept} picked={}",
            copied.len() - drawn.len(),
            picked()
        );
        undo(false).await;
        println!("bench select ctrl_undone {}", filed(&path) == drawn);
        super::git::xtest(&lasso(round_left, true)).await;
        let between = (150.0, (LEFT[0] + LEFT[1]) / 2.0);
        super::git::xtest(&drag_by("shift", between, 60.0, 15.0).unwrap_or_default()).await;
        save().await;
        let after = filed(&path);
        let landed: Vec<&(i32, i32)> = after.iter().filter(|p| !drawn.contains(p)).collect();
        println!("bench select shift_dragged to={landed:?}");
        undo(false).await;
        println!("bench select shift_undone {}", filed(&path) == drawn);

        // Copied, and pasted a step down and right of it wherever the pointer is, which the
        // copies are then held as.
        let copied = reader.picked_box().map(|(_, b, _)| b);
        super::git::xtest(&format!("focus; {}; key ctrl+c", to((300.0, 500.0)))).await;
        let clipboard = reader.clipboard();
        let mime = (clipboard.formats()).contain_mime_type("application/x-accent-pdf-ink");
        // A picture of it for other applications, the PNG at twice 96 pixels an inch.
        let png = crate::clipboard::read(&clipboard, "image/png").await;
        let png = png.and_then(|png| gdk::Texture::from_bytes(&glib::Bytes::from(&png)).ok());
        // The two lines' box: 100 points across and 60 down, and the 2 point width round them.
        let px = |side: f32| (side * 2.0 * 96.0 / 72.0).round() as i32;
        let want = (px(102.0), px(LEFT[1] - LEFT[0] + 2.0));
        let png = png.map(|png| (png.width(), png.height()));
        let sized = png == Some(want);
        let svg = crate::clipboard::read(&clipboard, "image/svg+xml").await;
        let svg = svg.is_some_and(|svg| String::from_utf8_lossy(&svg).contains("<svg"));
        println!("bench select copied mime={mime} png={png:?} png_sized={sized} svg={svg}");
        super::git::xtest("key ctrl+v").await;
        save().await;
        let on_paper = reader.picked_box().is_some_and(|(page, b, _)| {
            let (w, h) = pdf.page_size(page).unwrap_or_default();
            b.left >= 0.0 && b.top >= 0.0 && b.right <= w && b.bottom <= h
        });
        let stepped = reader
            .picked_box()
            .zip(copied)
            .is_some_and(|((_, b, _), c)| {
                (b.left - c.left - 10.0).abs() < 0.5 && (b.top - c.top - 10.0).abs() < 0.5
            });
        println!(
            "bench select pasted +{} picked={} on_paper={on_paper} stepped={stepped}",
            filed(&path).len() - drawn.len(),
            picked()
        );
        undo(false).await;
        println!("bench select paste_undone {}", filed(&path) == drawn);

        // Only what is held moves (user decision 2026-11-18): a drag from the rectangle's edge,
        // which is not held, draws a lasso round the two lines and moves nothing, and with Ctrl
        // one round the text adds it to them.
        let through = |points: &[(f32, f32)]| {
            let mut steps = vec![to(points[0]), "down".to_string()];
            for leg in points.windows(2) {
                let ((x0, y0), (x1, y1)) = (leg[0], leg[1]);
                for k in 1..=10 {
                    let t = k as f32 / 10.0;
                    steps.push(to((x0 + (x1 - x0) * t, y0 + (y1 - y0) * t)));
                    steps.push("sleep 0.01".to_string());
                }
            }
            steps.push("up".to_string());
            steps.join("; ")
        };
        super::git::xtest(&click((300.0, 700.0))).await;
        let edge = (RECT.0, 240.0);
        let round_lines = [
            edge,
            (80.0, 290.0),
            (80.0, 170.0),
            (230.0, 170.0),
            (300.0, 210.0),
        ];
        super::git::xtest(&through(&round_lines)).await;
        save().await;
        println!(
            "bench select lassoed_from_rect picked={} unmoved={}",
            picked(),
            filed(&path) == drawn
        );
        // The pointer says so: the move cursor over a line held, the arrow over the rectangle.
        let cursor = async |p: (f32, f32)| {
            super::git::xtest(&format!("{}; sleep 0.1", to(p))).await;
            let cursor = reader.cursor();
            cursor.and_then(|c| c.name()).map(|n| n.to_string())
        };
        let (held, not_held) = (cursor((120.0, LEFT[0])).await, cursor(edge).await);
        println!("bench select cursor held={held:?} not_held={not_held:?}");
        let round_text = [
            edge,
            (90.0, 320.0),
            (90.0, 360.0),
            (200.0, 360.0),
            (250.0, 300.0),
        ];
        let steps = format!("keydown ctrl; {}; keyup ctrl", through(&round_text));
        super::git::xtest(&steps).await;
        save().await;
        println!(
            "bench select ctrl_lassoed_from_rect picked={} unmoved={}",
            picked(),
            filed(&path) == drawn
        );
        super::git::xtest(&click((300.0, 700.0))).await;

        // The rectangle picked by its edge, and deleted; its empty middle picks nothing.
        super::git::xtest(&click((RECT.0, 240.0))).await;
        println!("bench select edge picked={}", picked());
        super::git::xtest("key Delete").await;
        save().await;
        println!("bench select deleted -{}", drawn.len() - filed(&path).len());
        undo(false).await;
        super::git::xtest(&click((400.0, 240.0))).await;
        println!("bench select middle picked={}", picked());

        // A line, then the text added with Ctrl; cut, and pasted back in its place.
        let steps = format!(
            "{}; keydown ctrl; {}; keyup ctrl",
            click((150.0, LEFT[0])),
            click((TEXT.0 + 10.0, TEXT.1 + 8.0))
        );
        super::git::xtest(&steps).await;
        println!("bench select added picked={}", picked());
        super::git::xtest("key ctrl+x").await;
        save().await;
        println!("bench select cut -{}", drawn.len() - filed(&path).len());
        super::git::xtest(&format!("{}; key ctrl+v", to((300.0, 600.0)))).await;
        save().await;
        println!(
            "bench select cut_pasted {} picked={} in_place={}",
            filed(&path).len(),
            picked(),
            filed(&path) == drawn
        );
        undo(false).await;
        undo(false).await;
        println!("bench select cut_undone {}", filed(&path) == drawn);

        // Text from another application pastes as a text of ours, held, in the middle of what is
        // on screen of the page, a tab as four spaces and what Helvetica cannot set left out;
        // one Undo takes it off. Into a Text box being typed, Ctrl+V pastes into the box.
        reader.clipboard().set_text("Pasted\ttext\r\nline \u{2713}");
        super::git::xtest(&format!("{}; key ctrl+v", to((300.0, 600.0)))).await;
        save().await;
        let said = |path: &std::path::Path| -> Vec<String> {
            let doc = pdf::PdfDoc::open(path).ok();
            let texts = doc.and_then(|d| d.texts(0).ok()).unwrap_or_default();
            texts.into_iter().map(|t| t.typed.text).collect()
        };
        let centred =
            reader
                .picked_box()
                .zip(reader.visible_part(0))
                .is_some_and(|((_, b, _), v)| {
                    let middle = |a: f32, b: f32| (a + b) / 2.0;
                    (middle(b.left, b.right) - middle(v.left, v.right)).abs() < 1.0
                        && (middle(b.top, b.bottom) - middle(v.top, v.bottom)).abs() < 1.0
                });
        println!(
            "bench select text_pasted said={:?} picked={} centred={centred}",
            said(&path),
            picked()
        );
        undo(false).await;
        println!("bench select text_paste_undone {}", filed(&path) == drawn);
        app.pdf_mode(pdfview::Mode::Text);
        glib::timeout_future(Duration::from_millis(300)).await;
        super::git::xtest(&format!(
            "{}; key ctrl+v; sleep 0.2; key Escape",
            click((300.0, 450.0))
        ))
        .await;
        save().await;
        println!("bench select text_box_pasted said={:?}", said(&path));
        undo(false).await;
        app.pdf_mode(pdfview::Mode::Select);
        glib::timeout_future(Duration::from_millis(300)).await;

        // A click on the paper lets go, and Escape then puts the tool down.
        super::git::xtest(&click((300.0, 700.0))).await;
        let let_go = picked();
        super::git::xtest("key Escape").await;
        println!(
            "bench select clicked_away picked={let_go} mode={:?}",
            pdf.mode()
        );
        app.pdf_mode(pdfview::Mode::Select);
        glib::timeout_future(Duration::from_secs(1)).await;

        // Both lines stretched by the group's bottom-right corner, 40 px each way, then back.
        super::git::xtest(&lasso(round_left, true)).await;
        if let Some((page, b, _)) = reader.picked_box()
            && let Some(r) = reader.widget_rect(page, &b)
        {
            let p = graphene::Point::new((r.x() + r.width()) as f32, (r.y() + r.height()) as f32);
            let p = view.compute_point(&app.window, &p).unwrap_or(p);
            let (x, y) = (f64::from(p.x()) + sx, f64::from(p.y()) + sy);
            let steps = format!(
                "move {x:.0} {y:.0}; down; sleep 0.1; move {:.0} {:.0}; sleep 0.1; \
                 move {:.0} {:.0}; sleep 0.1; up",
                x + 20.0,
                y + 20.0,
                x + 40.0,
                y + 40.0
            );
            super::git::xtest(&steps).await;
        }
        save().await;
        let widths = |path: &std::path::Path| -> Vec<i32> {
            let doc = pdf::PdfDoc::open(path).ok();
            let inks = doc.and_then(|d| d.inks(0).ok()).unwrap_or_default();
            let mut w: Vec<i32> = inks
                .iter()
                .map(|i| i.bounds.width().round() as i32)
                .collect();
            w.sort();
            w
        };
        println!("bench select scaled widths={:?}", widths(&path));
        undo(false).await;

        // Duplicated a step down and right, the copies held; then the arrows, a step each.
        super::git::xtest(&lasso(round_left, true)).await;
        super::git::xtest("key ctrl+d").await;
        save().await;
        let shifted = reader
            .picked_box()
            .map(|(_, b, _)| (b.left.round(), b.top.round()));
        println!(
            "bench select duplicated +{} picked={} box={shifted:?}",
            filed(&path).len() - drawn.len(),
            picked()
        );
        undo(false).await;
        super::git::xtest(&lasso(round_left, true)).await;
        super::git::xtest("key Right; sleep 0.2; key shift+Down").await;
        save().await;
        let nudged = filed(&path);
        let by: Vec<(i32, i32)> = (drawn.iter().zip(&nudged))
            .map(|(a, b)| (b.0 - a.0, b.1 - a.1))
            .filter(|d| *d != (0, 0))
            .collect();
        undo(false).await;
        undo(false).await;
        println!(
            "bench select nudged by={by:?} undone={}",
            filed(&path) == drawn
        );

        // The lines and the text held, and recoloured black through the ring's Colour, which
        // Escape puts away first; the pen keeps its colour, and one Undo gives every one back.
        let before = coloured(&path);
        super::git::xtest(&lasso(round_left, true)).await;
        let text = click((TEXT.0 + 10.0, TEXT.1 + 8.0));
        super::git::xtest(&format!("keydown ctrl; {text}; keyup ctrl")).await;
        let state = || pdf.ring().state();
        println!("bench select recolour picked={} {}", picked(), state());
        let ring = pdf.ring().widget().clone();
        let press = |tip: &str| {
            let shown =
                |w: &gtk::Widget| w.is_visible() && w.tooltip_text().as_deref() == Some(tip);
            let button = find_widget(&ring, &shown).and_downcast::<gtk::Button>();
            button.map(|b| b.emit_clicked()).is_some()
        };
        let out = press("Colour");
        println!("bench select colours_out={out} {}", state());
        super::git::xtest("key Escape").await;
        println!(
            "bench select colours_escaped picked={} {}",
            picked(),
            state()
        );
        press("Colour");
        let black = press("Black");
        save().await;
        let after = coloured(&path);
        let kept = before
            .iter()
            .map(|(at, _)| at)
            .eq(after.iter().map(|(at, _)| at));
        let colours: Vec<[u8; 3]> = after.iter().map(|(_, rgb)| *rgb).collect();
        let pen = app.config.borrow().drawing.pen_color;
        println!(
            "bench select recoloured black={black} order_kept={kept} colours={colours:?} \
             pen_colour={pen:?} picked={} {}",
            picked(),
            state()
        );
        // The swatches out over what they recoloured, light and dark.
        press("Colour");
        use accent_core::config::Theme;
        for (name, theme) in [("light", Theme::Light), ("dark", Theme::Dark)] {
            crate::theme::apply(theme);
            glib::timeout_future(Duration::from_millis(300)).await;
            pdf.restyle();
            style::bench_painted(&app.window, String::new).await;
            glib::timeout_future(Duration::from_secs(1)).await;
            picture(&view, &format!("select-colour-{name}.png"));
        }
        crate::theme::apply(Theme::Light);
        pdf.restyle();
        super::git::xtest("key Escape; sleep 0.2; key Escape").await;
        undo(false).await;
        println!("bench select recolour_undone {}", coloured(&path) == before);

        // The same through the palette's Recolour Selection, offered only while something is
        // held, and one Undo again.
        let offered = || (app.listed())("win.pdf-recolour-6");
        let idle = offered();
        super::git::xtest(&lasso(round_left, true)).await;
        super::git::xtest(&format!("keydown ctrl; {text}; keyup ctrl")).await;
        let held = offered();
        let _ = WidgetExt::activate_action(&app.window, "win.pdf-recolour-6", None);
        save().await;
        let colours: Vec<[u8; 3]> = coloured(&path).iter().map(|(_, rgb)| *rgb).collect();
        let pen = app.config.borrow().drawing.pen_color;
        println!(
            "bench select palette_recoloured offered={idle}/{held} colours={colours:?} \
             pen_colour={pen:?} {}",
            state()
        );
        super::git::xtest("key Escape").await;
        undo(false).await;
        println!("bench select palette_undone {}", coloured(&path) == before);

        // The group with its handles, and a lasso being drawn, light and dark.
        super::git::xtest(&lasso(round_left, true)).await;
        for (name, theme) in [("light", Theme::Light), ("dark", Theme::Dark)] {
            crate::theme::apply(theme);
            glib::timeout_future(Duration::from_millis(300)).await;
            pdf.restyle();
            style::bench_painted(&app.window, String::new).await;
            glib::timeout_future(Duration::from_secs(1)).await;
            picture(&view, &format!("select-{name}.png"));
            let round_rect = [
                (330.0, 180.0),
                (470.0, 180.0),
                (470.0, 300.0),
                (330.0, 300.0),
            ];
            super::git::xtest(&lasso(round_rect, false)).await;
            picture(&view, &format!("select-lasso-{name}.png"));
            super::git::xtest("up").await;
        }
        crate::theme::apply(Theme::Light);

        // A line drawn with Shift 90 pt across and 80 down keeps to 45°, and one Undo takes it.
        let inks = || pdf::PdfDoc::open(&path).ok().and_then(|d| d.inks(0).ok());
        let before = inks().map_or(0, |inks| inks.len());
        app.pdf_mode(pdfview::Mode::Line);
        glib::timeout_future(Duration::from_secs(1)).await;
        if let (Some((x0, y0)), Some((x1, y1))) = (at((300.0, 400.0)), at((390.0, 480.0))) {
            let steps = format!(
                "keydown shift; move {x0:.0} {y0:.0}; down; sleep 0.1; move {:.0} {:.0}; \
                 sleep 0.1; move {x1:.0} {y1:.0}; sleep 0.1; up; keyup shift",
                (x0 + x1) / 2.0,
                (y0 + y1) / 2.0
            );
            super::git::xtest(&steps).await;
        }
        save().await;
        let after = inks();
        let added = after
            .as_ref()
            .map_or(0, |inks| inks.len())
            .saturating_sub(before);
        let ends = after.and_then(|inks| {
            let points = &inks.last()?.points;
            Some((*points.first()?, *points.last()?))
        });
        let angle =
            ends.map(|(a, b)| ((b.1 - a.1).atan2(b.0 - a.0).to_degrees() * 10.0).round() / 10.0);
        println!("bench select shift_line +{added} angle={angle:?}");
        undo(false).await;
        app.pdf_mode(pdfview::Mode::Select);

        // `Ctrl+A` holds every stroke and text of ours on the page, which `Delete` takes off as
        // one step and one Undo puts back.
        let all = filed(&path);
        super::git::xtest("key ctrl+a").await;
        let held = picked();
        super::git::xtest("key Delete").await;
        save().await;
        let deleted = filed(&path).is_empty();
        undo(false).await;
        let undone = filed(&path) == all;
        let of = all.len();
        println!("bench select all picked={held} of={of} deleted={deleted} undone={undone}");

        if fill > 0 {
            timed(&app, &pdf, &reader, &path, fill).await;
        }
        from_reading(&app, &rel).await;
        foreign(&app, &rel).await;
        bench_quit(&app);
    });
}

/// `n` strokes put down the first page's left edge, then all of them held and moved down a
/// point, and deleted, each as one step: the render thread's time for each.
async fn timed(
    app: &Rc<App>,
    pdf: &Rc<pdftab::PdfTab>,
    reader: &pdfview::PdfView,
    path: &std::path::Path,
    n: usize,
) {
    pdf.flush_blocking();
    if let Err(e) = super::pdf_draw::fill_first_page(path, n) {
        return println!("bench select fill_failed {e:#}");
    }
    // The tab reads the file again once its change has settled.
    glib::timeout_future(Duration::from_secs(3)).await;
    app.pdf_mode(pdfview::Mode::Read);
    app.pdf_mode(pdfview::Mode::Select);
    glib::timeout_future(Duration::from_secs(2)).await;
    let (_, held) = reader.inks_heard(0);
    let items: Vec<_> = (held.unwrap_or_default().iter())
        .filter(|(_, ink)| ink.bounds.left < 30.0)
        .map(crate::pdf::tools::Picked::stroke)
        .collect();
    let count = items.len();
    // Once the render thread's time has not moved for half a second: a reload reads every page's
    // comments, which on a long document is seconds of it.
    let quiet = async || {
        let mut last = super::pdf::render_cpu_ms();
        for _ in 0..120 {
            glib::timeout_future(Duration::from_millis(500)).await;
            let now = super::pdf::render_cpu_ms();
            if now - last < 2.0 {
                break;
            }
            last = now;
        }
    };
    let spent = async |what: &str, run: &dyn Fn()| {
        quiet().await;
        let cpu = super::pdf::render_cpu_ms();
        let t = Instant::now();
        run();
        quiet().await;
        println!(
            "bench select timed {what} strokes={count} render_cpu_ms={:.0} until_quiet_ms={}",
            super::pdf::render_cpu_ms() - cpu,
            t.elapsed().as_millis()
        );
    };
    reader.pick(0, items);
    spent("move", &|| {
        reader.nudge(0.0, 1.0);
    })
    .await;
    spent("delete", &|| pdf.delete_picked()).await;
}

/// Select All Drawings from the palette on a tab of its own read without a tool in hand, whose
/// strokes the tools have not been told of: it picks Select up and holds the two lines, the
/// rectangle and the text once their lists come. Writes `select-all.pdf` beside `rel`.
async fn from_reading(app: &Rc<App>, rel: &str) {
    let rel = std::path::Path::new(rel).with_file_name("select-all.pdf");
    let path = app.root().join(&rel);
    let blank = pdf::blank_pdf(pdf::A4).map_err(anyhow::Error::from);
    let written = blank.and_then(|bytes| Ok(std::fs::write(&path, bytes)?));
    if let Err(e) = written.and_then(|()| draw(&path)) {
        return println!("bench select from_reading failed {e:#}");
    }
    let Some(pdf) = opened(app, &rel.to_string_lossy()).await else {
        return println!("bench select from_reading no_tab");
    };
    let view = pdf.views()[0].clone();
    let Some(reader) = view.downcast_ref::<pdfview::PdfView>().cloned() else {
        return;
    };
    app.pdf_mode(pdfview::Mode::Read);
    let listed = reader.inks_heard(0).1.is_some();
    let _ = WidgetExt::activate_action(&app.window, "win.pdf-select-all", None);
    let picked = || reader.picked_box().map(|(_, _, n)| n);
    let held = until("select", "all from reading", 5_000, picked).await;
    println!(
        "bench select from_reading listed_before={listed} picked={} mode={:?}",
        held.unwrap_or(0),
        pdf.mode()
    );
}

/// A page with another editor's `/Ink`: two red lines in an X from (100, 200) to (200, 300),
/// top-left page points, by Ada, drawn by its own appearance stream and named by its `/InkList`.
fn foreign_pdf() -> Vec<u8> {
    let stream = "1 0 0 RG 2 w 100 642 m 200 542 l S 100 542 m 200 642 l S";
    let objects = [
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_string(),
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]/Annots[4 0 R]>>".to_string(),
        "<</Type/Annot/Subtype/Ink/Rect[90 532 210 652]/C[1 0 0]/T(Ada)\
         /InkList[[100 642 200 542][100 542 200 642]]/AP<</N 5 0 R>>/F 4>>"
            .to_string(),
        format!(
            "<</Type/XObject/Subtype/Form/BBox[90 532 210 652]/Length {}>>stream\n{stream}\nendstream",
            stream.len()
        ),
    ];
    let mut out = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (i, o) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.push_str(&format!("{} 0 obj\n{o}\nendobj\n", i + 1));
    }
    let xref = out.len();
    let size = objects.len() + 1;
    out.push_str(&format!("xref\n0 {size}\n0000000000 65535 f \n"));
    for at in offsets {
        out.push_str(&format!("{at:010} 00000 n \n"));
    }
    out.push_str(&format!(
        "trailer\n<</Size {size}/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n"
    ));
    out.into_bytes()
}

/// Another editor's stroke beside `rel`, left out by `Ctrl+A`, picked where its lines cross and
/// recoloured black: it is drawn again as two strokes of ours, which Select holds in its place, and
/// one Undo puts it back.
async fn foreign(app: &Rc<App>, rel: &str) {
    let rel = std::path::Path::new(rel).with_file_name("select-foreign.pdf");
    let path = app.root().join(&rel);
    if let Err(e) = std::fs::write(&path, foreign_pdf()) {
        return println!("bench select foreign_failed {e}");
    }
    let Some(pdf) = opened(app, &rel.to_string_lossy()).await else {
        return println!("bench select foreign no_tab");
    };
    let view = pdf.views()[0].clone();
    let Some(reader) = view.downcast_ref::<pdfview::PdfView>().cloned() else {
        return;
    };
    app.pdf_mode(pdfview::Mode::Select);
    glib::timeout_future(Duration::from_secs(2)).await;
    let (sx, sy) = app.window.surface_transform();
    let Some(r) = reader.widget_rect(0, &Rect::from_corners((150.0, 250.0), (150.0, 250.0))) else {
        return;
    };
    let p = graphene::Point::new(r.x() as f32, r.y() as f32);
    let p = view.compute_point(&app.window, &p).unwrap_or(p);
    let (x, y) = (f64::from(p.x()) + sx, f64::from(p.y()) + sy);
    let picked = || reader.picked_box().map_or(0, |(_, _, n)| n);
    // `Ctrl+A` leaves another editor's stroke out, even one held.
    super::git::xtest(&format!("move {x:.0} {y:.0}; down; up; sleep 0.2")).await;
    let held = picked();
    super::git::xtest("key ctrl+a").await;
    println!("bench select foreign all held={held} picked={}", picked());
    super::git::xtest(&format!("move {x:.0} {y:.0}; down; up; sleep 0.2")).await;
    println!(
        "bench select foreign picked={} {}",
        picked(),
        pdf.ring().state()
    );
    let ring = pdf.ring().widget().clone();
    for tip in ["Colour", "Black"] {
        let shown = |w: &gtk::Widget| w.is_visible() && w.tooltip_text().as_deref() == Some(tip);
        if let Some(button) = find_widget(&ring, &shown).and_downcast::<gtk::Button>() {
            button.emit_clicked();
        }
    }
    pdf.flush();
    written(app).await;
    let strokes = |path: &std::path::Path| -> Vec<[u8; 4]> {
        let doc = pdf::PdfDoc::open(path).ok();
        let inks = doc.and_then(|d| d.inks(0).ok()).unwrap_or_default();
        inks.iter().map(|i| i.style.rgba).collect()
    };
    println!(
        "bench select foreign_recoloured strokes={:?} picked={} {}",
        strokes(&path),
        picked(),
        pdf.ring().state()
    );
    let _ = WidgetExt::activate_action(&app.window, "win.pdf-undo", None);
    pdf.flush();
    written(app).await;
    println!("bench select foreign_undone strokes={:?}", strokes(&path));
}

/// What the page `view` is in shows, pictured into `$TMPDIR`.
fn picture(view: &gtk::Widget, name: &str) {
    let dir = std::env::var("TMPDIR").unwrap_or_else(|_| "/tmp".to_string());
    if let Some(overlay) = view.parent().and_then(|scroller| scroller.parent()) {
        super::diagram::shoot(&overlay, &std::path::Path::new(&dir).join(name));
    }
}

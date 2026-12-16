//! A page turned by `/Rotate` and shown from a box whose corner is not 0 0, every quarter turn
//! round: what is read off it is where pdfium draws it, and what is written onto it at a point of
//! the page as it is shown is drawn there, after a save and a reopen too.

use super::*;

/// The box of its space each page shows, `[left bottom right top]`: 400 × 300 points.
const SHOWN: [f32; 4] = [50.0, 100.0, 450.0, 400.0];

/// Each quarter turn, with the box shown as the `/MediaBox` and as a `/CropBox` inside a larger
/// one.
const TURNS: [(u16, bool); 8] = [
    (0, false),
    (90, false),
    (180, false),
    (270, false),
    (0, true),
    (90, true),
    (180, true),
    (270, true),
];

/// A page showing [`SHOWN`] of its space turned `rotate` degrees, as its `/MediaBox` or, with
/// `crop`, as a `/CropBox`, carrying the annotations `annots`, objects 6 on, and `more` objects
/// after them. With `text`, a line of red Helvetica from the middle of the box, turned back the
/// other way, so it reads upright as the page is shown, as a landscape page set sideways does.
fn turned(rotate: u16, crop: bool, text: bool, annots: &[String], more: &[String]) -> Vec<u8> {
    let [l, b, r, t] = SHOWN;
    let boxes = match crop {
        true => format!("/MediaBox[0 0 600 500]/CropBox[{l} {b} {r} {t}]"),
        false => format!("/MediaBox[{l} {b} {r} {t}]"),
    };
    let back = match rotate {
        90 => "0 1 -1 0",
        180 => "-1 0 0 -1",
        270 => "0 -1 1 0",
        _ => "1 0 0 1",
    };
    let content = match text {
        true => format!("BT /F1 24 Tf 1 0 0 rg {back} 250 250 Tm (Hello) Tj ET"),
        false => String::new(),
    };
    let refs: String = (0..annots.len())
        .map(|i| format!("{} 0 R ", i + 6))
        .collect();
    let mut objs = vec![
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_string(),
        format!(
            "<</Type/Page/Parent 2 0 R{boxes}/Rotate {rotate}/Resources<</Font<</F1 4 0 R>>>>\
             /Contents 5 0 R/Annots[{refs}]>>"
        ),
        "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".to_string(),
        format!("<</Length {}>>stream\n{content}\nendstream", content.len()),
    ];
    objs.extend(annots.iter().chain(more).cloned());
    pdf_of(&objs)
}

/// A form drawing `content` in the box `bbox` of the page's own space.
fn form(bbox: &str, content: &str) -> String {
    format!(
        "<</Type/XObject/Subtype/Form/BBox[{bbox}]/Length {}>>stream\n{content}\nendstream",
        content.len()
    )
}

/// The box round what pdfium draws inside `within` on page 0 that `like` says, at 2 px a point,
/// in top-left points of the page as it is shown.
fn drawn_in(doc: &PdfDoc, within: Rect, like: fn([u8; 4]) -> bool) -> Option<Rect> {
    let image = doc.render_page(0, 2.0, Theme::Plain).unwrap();
    let w = image.width as usize;
    (image.data.as_chunks::<4>().0.iter().enumerate())
        .filter(|(_, px)| like(**px))
        .map(|(i, _)| {
            let (x, y) = ((i % w) as f32 / 2.0, (i / w) as f32 / 2.0);
            Rect::from_corners((x, y), (x + 0.5, y + 0.5))
        })
        .filter(|px| within.contains((px.left, px.top)))
        .reduce(Rect::union)
}

/// [`drawn_in`] over the whole page.
fn drawn(doc: &PdfDoc, like: fn([u8; 4]) -> bool) -> Option<Rect> {
    drawn_in(doc, Rect::from_corners((0.0, 0.0), (1e4, 1e4)), like)
}

fn red(px: [u8; 4]) -> bool {
    px[0] > 200 && px[1] < 100 && px[2] < 100
}

fn green(px: [u8; 4]) -> bool {
    px[1] > 200 && px[0] < 100 && px[2] < 100
}

fn blue(px: [u8; 4]) -> bool {
    px[2] > 200 && px[0] < 100 && px[1] < 100
}

/// Whether every edge of `a` is within `by` points of `b`'s.
fn near(a: Rect, b: Rect, by: f32) -> bool {
    [
        a.left - b.left,
        a.top - b.top,
        a.right - b.right,
        a.bottom - b.bottom,
    ]
    .iter()
    .all(|d| d.abs() <= by)
}

/// `r` moved `(dx, dy)`.
fn moved(r: Rect, (dx, dy): (f32, f32)) -> Rect {
    Rect::from_corners((r.left + dx, r.top + dy), (r.right + dx, r.bottom + dy))
}

/// Text, its selection and its search marks, another reader's highlight and comment and another
/// editor's stroke are each read where pdfium draws them, the text as one line.
#[test]
fn what_is_read_off_a_turned_page_is_where_pdfium_draws_it() {
    let annots = [
        // A blue highlight, in the order of ISO 32000-1's quads, with a comment.
        "<</Type/Annot/Subtype/Highlight/Rect[100 300 200 330]\
         /QuadPoints[100 330 200 330 100 300 200 300]/C[0 0 1]/F 4/Contents(marked)>>"
            .to_string(),
        // A green line of another editor's, its appearance drawn in the page's space.
        "<</Type/Annot/Subtype/Ink/Rect[300 140 340 200]/InkList[[320 150 320 190]]/C[0 1 0]\
         /BS<</W 4>>/F 4/AP<</N 8 0 R>>/Contents(a line)>>"
            .to_string(),
    ];
    let forms = [form("300 140 340 200", LINE)];
    for (rotate, crop) in TURNS {
        let case = format!("/Rotate {rotate} crop={crop}");
        let Some((_dir, doc)) = open_pdf(&turned(rotate, crop, true, &annots, &forms)) else {
            return;
        };
        let glyphs = doc.page_text(0).unwrap();
        let text: String = glyphs.iter().map(|g| g.ch).collect();
        assert_eq!(text.trim(), "Hello", "{case}");
        let union = (glyphs.iter().map(|g| g.rect)).reduce(Rect::union).unwrap();
        let ink = drawn(&doc, red).unwrap();
        let (a, b) = ((ink.left, ink.top), (ink.right, ink.bottom));
        assert!(
            union.grow(1.0).contains(a) && union.grow(1.0).contains(b),
            "{case}: glyphs {union:?}, drawn {ink:?}"
        );
        assert!(union.width() > union.height(), "{case}: upright {union:?}");
        let sel = Selection {
            page: 0,
            start: 0,
            end: glyphs.len(),
        };
        let link = selection_link(&glyphs, "a.pdf", &sel);
        assert!(link.link.contains("selection=0,0,0,5"), "{case}: {link:?}");
        assert!(near(link.quads[0], union, 0.01), "{case}: {link:?}");
        // Round what it draws, as pdfium marks a match.
        let found = doc.search(0, "Hello", Default::default()).unwrap();
        assert!(near(found[0][0], ink, 1.0), "{case}: {found:?}");
        // The find bar's mark is round the glyphs as the selection's quad is.
        let marks = doc.search_marks(0, "Hello", Default::default()).unwrap();
        assert!(near(marks[0], union, 0.01), "{case}: {marks:?}");

        let marked = drawn(&doc, blue).unwrap();
        let highlights = doc.highlights_on(0).unwrap();
        assert!(
            near(highlights[0].quads[0], marked, 1.0),
            "{case}: {marked:?}"
        );
        let line = drawn(&doc, green).unwrap();
        let comments = doc.comments(0).unwrap();
        assert_eq!(comments.len(), 2, "{case}");
        assert!(near(comments[0].areas[0], marked, 1.0), "{case}");
        assert!(
            comments[1].areas[0]
                .grow(0.5)
                .contains((line.left, line.top)),
            "{case}"
        );
        let stroke = &doc.inks(0).unwrap()[0];
        let points = (stroke.points.iter().map(|&p| Rect::from_corners(p, p)))
            .reduce(Rect::union)
            .unwrap();
        assert!(
            near(points.grow(2.0), line, 1.0),
            "{case}: {points:?}, drawn {line:?}"
        );
    }
}

/// A sticky note that does not turn with the page (`/F` NoRotate) answers where pdfium draws it,
/// upright.
#[test]
fn a_note_that_does_not_turn_answers_where_pdfium_draws_it() {
    let note = [
        "<</Type/Annot/Subtype/Text/Rect[300 150 320 170]/C[0 0 1]/F 28/Contents(note)>>"
            .to_string(),
    ];
    for (rotate, crop) in TURNS {
        let case = format!("/Rotate {rotate} crop={crop}");
        let Some((_dir, doc)) = open_pdf(&turned(rotate, crop, false, &note, &[])) else {
            return;
        };
        let icon = drawn(&doc, |px| px[..3].iter().any(|&c| c < 200)).unwrap();
        let area = doc.comments(0).unwrap()[0].areas[0];
        assert!(near(area, icon, 0.5), "{case}: {area:?}, drawn {icon:?}");
    }
}

/// SyncTeX's point for where "Hello" starts, 250 250 of the page's space, taken from the top
/// left of the `/MediaBox` as TeX sets a page, is where pdfium draws its baseline begin on the
/// page as it is shown, and that point is SyncTeX's again.
#[test]
fn synctex_points_go_through_the_media_box_onto_the_page_as_shown() {
    for (rotate, crop) in TURNS {
        let case = format!("/Rotate {rotate} crop={crop}");
        let Some((_dir, doc)) = open_pdf(&turned(rotate, crop, true, &[], &[])) else {
            return;
        };
        let [left, _, _, top] = if crop {
            [0.0, 0.0, 600.0, 500.0]
        } else {
            SHOWN
        };
        let start = (250.0 - left, top - 250.0);
        let tex = doc.tex_page(0).unwrap();
        let (x, y) = tex.shown(start);
        // Helvetica's H stands 1.9 points right of where its text starts at 24 points.
        let ink = drawn(&doc, red).unwrap();
        let on = (x + 1.9 - ink.left).abs() < 1.0 && (y - ink.bottom).abs() < 1.0;
        assert!(on, "{case}: {:?}, drawn {ink:?}", (x, y));
        let (u, v) = tex.tex((x, y));
        let back = (u - start.0).abs() < 0.01 && (v - start.1).abs() < 0.01;
        assert!(back, "{case}: {:?}", (u, v));
    }
}

/// Another editor's green line down the page's space from (320, 150) to (320, 190), 4 points
/// wide with round caps.
const LINE: &str = "0 1 0 RG 4 w 1 J 320 150 m 320 190 l S";

const RED: InkStyle = InkStyle {
    width: 2.0,
    rgba: [255, 0, 0, 255],
    multiply: false,
};

/// A stroke drawn at points of the page as it is shown is drawn there, after a save and a reopen
/// too, read back through them, moved by Select where the move takes it, and cut by the eraser
/// where the eraser passed.
#[test]
fn a_stroke_on_a_turned_page_lands_where_it_was_drawn() {
    // Straight down to the right, so the curve through them is the line, which a mirror would
    // draw down to the left inside the same box.
    let points = [(40.0, 40.0), (70.0, 65.0), (100.0, 90.0)];
    let along = Rect::from_corners((40.0, 40.0), (100.0, 90.0)).grow(RED.width / 2.0);
    let at_point = |(x, y): (f32, f32)| Rect::from_corners((x - 2.0, y - 2.0), (x + 2.0, y + 2.0));
    for (rotate, crop) in TURNS {
        let case = format!("/Rotate {rotate} crop={crop}");
        let Some((dir, mut doc)) = open_pdf(&turned(rotate, crop, false, &[], &[])) else {
            return;
        };
        let (_, at) = doc.add_ink(0, &points, RED, 4.0).unwrap();
        let back = reopen(&dir, &doc);
        for doc in [&doc, &back] {
            assert!(near(drawn(doc, red).unwrap(), along, 1.0), "{case}");
            for p in points {
                assert!(drawn_in(doc, at_point(p), red).is_some(), "{case}: {p:?}");
            }
            assert_eq!(drawn_in(doc, at_point((100.0, 40.0)), red), None, "{case}");
            let inks = doc.inks(0).unwrap();
            assert!(inks[0].ours, "{case}");
            let ends = [inks[0].points[0], *inks[0].points.last().unwrap()];
            let close = |(x, y): (f32, f32), (u, v): (f32, f32)| (x - u).hypot(y - v) < 0.01;
            assert!(
                close(ends[0], points[0]) && close(ends[1], points[2]),
                "{case}: {ends:?}"
            );
        }
        let by = (20.0, 10.0);
        doc.transform_ink(0, at, [1.0, 0.0, 0.0, 1.0, by.0, by.1])
            .unwrap();
        assert!(
            near(drawn(&doc, red).unwrap(), moved(along, by), 1.0),
            "{case}"
        );
        // Across its middle, at (90, 75) once moved.
        let cut = doc
            .cut_ink(0, at, (80.0, 85.0), (100.0, 65.0), 3.0)
            .unwrap();
        assert_eq!(cut.map(|c| c.left.len()), Some(2), "{case}");
        let back = reopen(&dir, &doc);
        let gap = Rect::from_corners((88.5, 73.5), (91.5, 76.5));
        assert_eq!(drawn_in(&back, gap, red), None, "{case}");
        assert!(
            near(drawn(&back, red).unwrap(), moved(along, by), 1.0),
            "{case}"
        );
    }
}

/// Another editor's stroke on a turned page moves where Select takes it, its `/Rect` and
/// `/InkList` moved, and turns about its middle as a picture, its appearance turned.
#[test]
fn another_editors_stroke_on_a_turned_page_moves_and_turns_where_it_shows() {
    let annots = [
        "<</Type/Annot/Subtype/Ink/Rect[300 140 340 200]/InkList[[320 150 320 190]]\
         /C[0 1 0]/BS<</W 4>>/F 4/AP<</N 7 0 R>>>>"
            .to_string(),
    ];
    let forms = [form("300 140 340 200", LINE)];
    for (rotate, crop) in TURNS {
        let case = format!("/Rotate {rotate} crop={crop}");
        let Some((dir, mut doc)) = open_pdf(&turned(rotate, crop, false, &annots, &forms)) else {
            return;
        };
        let at = doc.inks(0).unwrap()[0].at;
        let was = drawn(&doc, green).unwrap();
        let by = (15.0, 25.0);
        doc.transform_ink(0, at, [1.0, 0.0, 0.0, 1.0, by.0, by.1])
            .unwrap();
        let now = drawn(&doc, green).unwrap();
        assert!(near(now, moved(was, by), 1.0), "{case}: {was:?} to {now:?}");
        // A quarter turn about its middle.
        let (cx, cy) = ((now.left + now.right) / 2.0, (now.top + now.bottom) / 2.0);
        let quarter = [0.0, 1.0, -1.0, 0.0, cx + cy, cy - cx];
        doc.transform_ink(0, at, quarter).unwrap();
        let back = reopen(&dir, &doc);
        let turned = drawn(&back, green).unwrap();
        assert!(
            near(turned, now.under(quarter), 1.0),
            "{case}: {now:?} to {turned:?}"
        );
    }
}

const TYPED: TextStyle = TextStyle {
    size: 20.0,
    rgb: [255, 0, 0],
};

/// Text typed on a turned page reads upright as the page is shown, in its box where it was typed,
/// after a save and a reopen too, and moves where Select takes it.
#[test]
fn text_typed_on_a_turned_page_reads_upright_where_it_was_typed() {
    for (rotate, crop) in TURNS {
        let case = format!("/Rotate {rotate} crop={crop}");
        let Some((dir, mut doc)) = open_pdf(&turned(rotate, crop, false, &[], &[])) else {
            return;
        };
        let (area, at) = doc.add_text(0, (40.0, 60.0), "Hello", TYPED).unwrap();
        // The turn its text is upright at, for an editor to set it upright again.
        let turn = (rotate > 0).then_some(accent_pdf::Object::Int(rotate.into()));
        let said = doc.cos.dict(at).unwrap().get(b"Rotate").cloned();
        assert_eq!(said, turn, "{case}");
        let back = reopen(&dir, &doc);
        for doc in [&doc, &back] {
            let texts = doc.texts(0).unwrap();
            let corner = texts[0].typed.at;
            assert!(
                (corner.0 - 40.0).abs() < 0.01 && (corner.1 - 60.0).abs() < 0.01,
                "{case}"
            );
            assert!(near(texts[0].bounds, area, 0.01), "{case}");
            let ink = drawn(doc, red).unwrap();
            let (a, b) = ((ink.left, ink.top), (ink.right, ink.bottom));
            assert!(
                area.contains(a) && area.contains(b),
                "{case}: {ink:?} in {area:?}"
            );
            assert!(ink.width() > 2.0 * ink.height(), "{case}: upright {ink:?}");
        }
        let was = drawn(&doc, red).unwrap();
        doc.transform_ink(0, at, [1.0, 0.0, 0.0, 1.0, 10.0, 5.0])
            .unwrap();
        assert!(
            near(drawn(&doc, red).unwrap(), moved(was, (10.0, 5.0)), 1.0),
            "{case}"
        );
    }
}

/// A picture pasted on a turned page shows upright where it was put, its left half red and its
/// right half blue, after a save and a reopen too.
#[test]
fn a_picture_pasted_on_a_turned_page_shows_upright_where_it_was_put() {
    // 40 × 20 pixels, so the blur pdfium scales it up with is under a point wide.
    let rgba: Vec<u8> = (0..800)
        .flat_map(|i| match i % 40 < 20 {
            true => [255, 0, 0, 255],
            false => [0, 0, 255, 255],
        })
        .collect();
    let picture = Picture::pixels(40, 20, &rgba);
    let place = [60.0, 0.0, 0.0, 30.0, 40.0, 50.0];
    for (rotate, crop) in TURNS {
        let case = format!("/Rotate {rotate} crop={crop}");
        let Some((dir, mut doc)) = open_pdf(&turned(rotate, crop, false, &[], &[])) else {
            return;
        };
        let clip = Clip::Image {
            place,
            picture: picture.clone(),
        };
        doc.paste(0, &[clip], IDENTITY).unwrap();
        let back = reopen(&dir, &doc);
        for doc in [&doc, &back] {
            let left = Rect::from_corners((40.0, 50.0), (70.0, 80.0));
            let right = Rect::from_corners((70.0, 50.0), (100.0, 80.0));
            assert!(near(drawn(doc, red).unwrap(), left, 1.0), "{case}");
            assert!(near(drawn(doc, blue).unwrap(), right, 1.0), "{case}");
            let bounds = doc.pictures(0).unwrap()[0].bounds;
            assert!(near(bounds, left.union(right), 0.01), "{case}: {bounds:?}");
        }
    }
}

/// An SVG's vectors, here a page drawn red on its left half and blue on its right through a
/// graphics state the copy brings along, pasted on a turned page show upright where they were put,
/// after a save and a reopen too. A copy carries the SVG's source back out of the file, which
/// pasted again shares the vectors written, while another document refuses it until they are
/// drawn again.
#[test]
fn an_svg_pasted_as_vectors_shows_upright_where_it_was_put() {
    let content = "/G gs 1 0 0 rg 0 0 20 20 re f 0 0 1 rg 20 0 20 20 re f";
    let vectors = pdf_of(&[
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_string(),
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 40 20]/Contents 4 0 R\
         /Resources<</ExtGState<</G 5 0 R>>>>/Group<</S/Transparency/CS/DeviceRGB>>>>"
            .to_string(),
        format!("<</Length {}>>stream\n{content}\nendstream", content.len()),
        "<</Type/ExtGState/ca 1>>".to_string(),
    ]);
    let source = b"<svg xmlns='http://www.w3.org/2000/svg' width='40' height='20'/>".to_vec();
    let picture = Picture::svg(source.clone(), (40, 20), vectors);
    let place = [60.0, 0.0, 0.0, 30.0, 40.0, 50.0];
    for (rotate, crop) in TURNS {
        let case = format!("/Rotate {rotate} crop={crop}");
        let Some((dir, mut doc)) = open_pdf(&turned(rotate, crop, false, &[], &[])) else {
            return;
        };
        let clip = Clip::Image {
            place,
            picture: picture.clone(),
        };
        let (_, objects) = doc.paste(0, &[clip], IDENTITY).unwrap();
        let back = reopen(&dir, &doc);
        for doc in [&doc, &back] {
            let left = Rect::from_corners((40.0, 50.0), (70.0, 80.0));
            let right = Rect::from_corners((70.0, 50.0), (100.0, 80.0));
            assert!(near(drawn(doc, red).unwrap(), left, 1.0), "{case}");
            assert!(near(drawn(doc, blue).unwrap(), right, 1.0), "{case}");
            let bounds = doc.pictures(0).unwrap()[0].bounds;
            assert!(near(bounds, left.union(right), 0.01), "{case}: {bounds:?}");
        }
        let copied = doc.clip(0, objects[0]).unwrap();
        let [Clip::Image { picture: again, .. }] = copied.as_slice() else {
            panic!("{case}: {copied:?}");
        };
        let read = (
            again.svg,
            &again.data,
            &again.drawn,
            again.width,
            again.height,
        );
        assert_eq!(read, (true, &source, &None, 40, 20), "{case}");
        doc.paste(0, &copied, [1.0, 0.0, 0.0, 1.0, 0.0, 100.0])
            .unwrap();
        let space = doc.space(0).unwrap();
        let annots = doc.cos.annots(0).unwrap();
        let images: Vec<Ref> = (annots.iter())
            .filter_map(|entry| Some(doc.cos.picture(entry, space)?.1))
            .collect();
        assert_eq!(images.len(), 2, "{case}");
        assert_eq!(images[0], images[1], "{case}: one form for both");
    }
    let Some((_dir, mut other)) = open_tiny() else {
        return;
    };
    let undrawn = Picture {
        drawn: None,
        ..picture
    };
    let clip = Clip::Image {
        place,
        picture: undrawn,
    };
    assert!(other.paste(0, &[clip], IDENTITY).is_err());
    assert!(other.pictures(0).unwrap().is_empty());
}

/// A highlight exported onto a turned page covers its quads, is read back as them, and is not
/// written twice.
#[test]
fn a_highlight_exported_onto_a_turned_page_covers_its_quads() {
    let quads = vec![Rect::from_corners((40.0, 60.0), (140.0, 80.0))];
    let highlights = [Highlight {
        page: 0,
        quads: quads.clone(),
        color: [255, 0, 0, 255],
        contents: Some("quoted".to_string()),
    }];
    for (rotate, crop) in TURNS {
        let case = format!("/Rotate {rotate} crop={crop}");
        let Some((dir, mut doc)) = open_pdf(&turned(rotate, crop, false, &[], &[])) else {
            return;
        };
        assert_eq!(doc.add_highlights(&highlights).unwrap(), 1);
        let back = reopen(&dir, &doc);
        assert!(
            same_quads(&back.highlights_on(0).unwrap()[0].quads, &quads),
            "{case}"
        );
        assert!(near(drawn(&back, red).unwrap(), quads[0], 1.0), "{case}");
        assert_eq!(doc.add_highlights(&highlights).unwrap(), 0, "{case}");
    }
}

/// A line and a text carried from an upright page onto a turned one, by the drag's map from the
/// first page's points into the second's, land where they were dropped as that page shows them,
/// the line red where pdfium draws it, in one step: Undo puts the line back between the two it
/// lay between and the text after them, and Redo carries both again, into the file saved too.
#[test]
fn a_selection_carried_onto_a_turned_page_lands_where_it_was_dropped() {
    let [l, b, r, t] = SHOWN;
    let red_ink = InkStyle {
        width: 2.0,
        rgba: [255, 0, 0, 255],
        multiply: false,
    };
    let black = InkStyle {
        rgba: [0, 0, 0, 255],
        ..red_ink
    };
    let style = TextStyle {
        size: 10.0,
        rgb: [0, 0, 0],
    };
    for (rotate, crop) in TURNS {
        let case = format!("/Rotate {rotate} crop={crop}");
        let boxes = match crop {
            true => format!("/MediaBox[0 0 600 500]/CropBox[{l} {b} {r} {t}]"),
            false => format!("/MediaBox[{l} {b} {r} {t}]"),
        };
        let objs = [
            "<</Type/Catalog/Pages 2 0 R>>".to_string(),
            "<</Type/Pages/Kids[3 0 R 4 0 R]/Count 2>>".to_string(),
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 400 300]>>".to_string(),
            format!("<</Type/Page/Parent 2 0 R{boxes}/Rotate {rotate}>>"),
        ];
        let Some((dir, mut doc)) = open_pdf(&pdf_of(&objs)) else {
            return;
        };
        let mut ink = Ink::default();
        for (y, style) in [(20.0, black), (40.0, red_ink), (60.0, black)] {
            let line = Shape::Line {
                a: (20.0, y),
                b: (80.0, y),
            };
            let (_, at) = doc.add_shape(0, line, style).unwrap();
            ink.drew(0, at);
        }
        let (_, at) = doc.add_text(0, (20.0, 80.0), "Hi", style).unwrap();
        ink.drew(0, at);
        let ids = |ink: &mut Ink, doc: &PdfDoc, page| -> Vec<u32> {
            let inks = ink.named(doc, page).into_iter().map(|(id, _)| id);
            inks.chain(ink.named_texts(doc, page).into_iter().map(|(id, _)| id))
                .collect()
        };
        let starts = |doc: &PdfDoc, page| -> Vec<(i32, i32)> {
            let inks = doc.inks(page).unwrap().into_iter().map(|i| i.points[0]);
            let texts = doc.texts(page).unwrap().into_iter().map(|t| t.typed.at);
            (inks.chain(texts))
                .map(|(x, y)| (x.round() as i32, y.round() as i32))
                .collect()
        };
        let before = starts(&doc, 0);
        let carried = ids(&mut ink, &doc, 0)[1..].to_vec();
        let m = [1.0, 0.0, 0.0, 1.0, 100.0, 50.0];
        let (taken, _, renamed) = ink.carry(&mut doc, 0, &carried, 1, m, false).unwrap();
        assert!(taken.is_some(), "{case}");
        assert_eq!(renamed.len(), 3, "{case}: one name each, {renamed:?}");
        assert_eq!(starts(&doc, 0), [(20, 20)], "{case}");
        assert_eq!(
            starts(&doc, 1),
            [(120, 90), (120, 110), (120, 130)],
            "{case}"
        );
        // The red line as the turned page shows it, at 2 px a point.
        let image = doc.render_page(1, 2.0, Theme::Plain).unwrap();
        let w = image.width as usize;
        let reds = (image.data.as_chunks::<4>().0.iter().enumerate())
            .filter(|(_, px)| red(**px))
            .map(|(i, _)| ((i % w) as f32 / 2.0, (i / w) as f32 / 2.0));
        let drawn = reds.map(|p| Rect::from_corners(p, p)).reduce(Rect::union);
        let line = Rect::from_corners((119.0, 89.0), (181.0, 91.0));
        assert!(near(drawn.unwrap(), line, 1.0), "{case}: {drawn:?}");

        ink.walk(&mut doc, false);
        assert_eq!(
            starts(&doc, 0),
            before,
            "{case}: one Undo, each in its place"
        );
        assert!(starts(&doc, 1).is_empty(), "{case}");
        ink.walk(&mut doc, true);
        assert_eq!(starts(&reopen(&dir, &doc), 1).len(), 3, "{case}");
    }
}

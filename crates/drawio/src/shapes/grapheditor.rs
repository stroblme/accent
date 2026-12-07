// Derived from draw.io js/grapheditor/Shapes.js and mxgraph/src/shape/mxArrowConnector.js (Apache-2.0, Copyright (c) 2006-2026 JGraph Holdings Ltd / draw.io AG), ported to Rust and modified for accent; see crates/drawio/NOTICE.
//! The shapes draw.io adds to mxGraph's (`Shapes.js`).

use super::mxgraph::{ellipse, rectangle};
use super::stencil::arc_to_curves;
use super::{
    Direction, Fill, Inset, LINE_ARCSIZE, Margins, Part, Pen, RECTANGLE_ROUNDING_FACTOR,
    add_points, polygon, polyline, quarter, rect,
};
use crate::geom::{PathCmd, Point, Rect, relative_ccw};
use crate::scene::{Cap, Join};
use crate::style::Resolved;

/// `mxConstants.ARROW_SIZE`: a flex arrow's head is `ARROW_SIZE / 5 · 3` long by default.
const ARROW_SIZE: f64 = 30.0;

/// Draw a filled, stroked `flexArrow` band and its heads (`mxArrowConnector.paintEdgeShape`,
/// `FlexArrowShape`). Traverse both sides, using mitres or outer quadratics for
/// `rounded=1`. With `curved=1`, follow a sampled curve trimmed at the heads.
/// Use draw.io's mitre limits: 1.42 for the band, 4 for the heads.
pub fn flex_arrow(points: &[Point], style: &Resolved, stroke_width: f64) -> Vec<Part> {
    if points.len() < 2 {
        return Vec::new();
    }
    let edge_width = style.num("width", 10.0) + (stroke_width - 1.0).max(0.0);
    let start_width = edge_width + style.num("startWidth", 20.0) + stroke_width;
    let end_width = edge_width + style.num("endWidth", 20.0) + stroke_width;
    // `none` is gone from a resolved style, so any value left is a head.
    let marker_start = style.get("startArrow").is_some();
    let marker_end = style.get("endArrow").is_some();
    // `arrowSpacing` is `mxConstants.ARROW_SPACING`, 0.
    let spacing = stroke_width / 2.0;
    let start_size = style.num("startSize", ARROW_SIZE / 5.0) * 3.0 + stroke_width;
    let end_size = style.num("endSize", ARROW_SIZE / 5.0) * 3.0 + stroke_width;

    let curved = style.flag("curved", false) && points.len() > 2;
    // Rounded joins would overshoot the fine polyline's short segments.
    let rounded = !curved && style.flag("rounded", false);
    let mut pts = points.to_vec();
    if curved {
        pts = curve_points(&pts);
        if marker_start {
            pts = trim_curve(&pts, spacing + start_size, true);
        }
        if marker_end {
            pts = trim_curve(&pts, spacing + end_size, false);
        }
    }
    let (p0, p1, pe) = (pts[0], pts[1], pts[pts.len() - 1]);

    let (dx, dy) = (p1.x - p0.x, p1.y - p0.y);
    let dist = dx.hypot(dy);
    if dist == 0.0 {
        return Vec::new();
    }
    let (mut nx, mut ny) = (dx / dist, dy / dist);
    let (start_nx, start_ny) = (nx, ny);
    let (mut nx1, mut ny1) = (nx, ny);
    let (orthx, orthy) = (edge_width * ny, -edge_width * nx);
    let mut path = Vec::new();
    // The inbound side, drawn in reverse once the far end is reached.
    let mut inbound = Vec::new();

    if marker_start {
        let head = arrow_head(p0, (nx, ny), spacing, start_size, edge_width, start_width);
        path.push(PathCmd::MoveTo(head[0]));
        path.extend(head[1..].iter().map(|&p| PathCmd::LineTo(p)));
    } else {
        let out_start = Point::new(
            p0.x + orthx / 2.0 + spacing * nx,
            p0.y + orthy / 2.0 + spacing * ny,
        );
        let in_end = Point::new(
            p0.x - orthx / 2.0 + spacing * nx,
            p0.y - orthy / 2.0 + spacing * ny,
        );
        path.push(PathCmd::MoveTo(in_end));
        path.push(PathCmd::LineTo(out_start));
    }

    for w in pts.windows(3) {
        // Which way the line bends here.
        let pos = relative_ccw(w[0], w[1], w[2]);
        let (dx1, dy1) = (w[2].x - w[1].x, w[2].y - w[1].y);
        let dist1 = dx1.hypot(dy1);
        if dist1 == 0.0 {
            continue;
        }
        (nx1, ny1) = (dx1 / dist1, dy1 / dist1);
        // The cosine of half the bend: how much further out than half the width the mitre lies.
        let tmp = ((nx * nx1 + ny * ny1 + 1.0) / 2.0).sqrt().max(0.04);
        let (nx2, ny2) = (nx + nx1, ny + ny1);
        let dist2 = nx2.hypot(ny2);
        if dist2 == 0.0 {
            continue;
        }
        let (nx2, ny2) = (nx2 / dist2, ny2 / dist2);
        // Wider strokes need a wider minimum bend.
        let width_factor = tmp.max((stroke_width / 200.0 + 0.04).min(0.35));
        let angle_factor = match pos != 0 && rounded {
            true => width_factor.max(0.1),
            false => tmp.max(0.06),
        };
        let d = edge_width / 2.0 / angle_factor;
        let out = Point::new(w[1].x + ny2 * d, w[1].y - nx2 * d);
        let inn = Point::new(w[1].x - ny2 * d, w[1].y + nx2 * d);
        // Where the band's sides along either segment meet the bend's inner corner `from`,
        // offset across by the width.
        let side = |from: Point, (sx, sy): (f64, f64), sign: f64| {
            Point::new(
                from.x + sign * sy * edge_width,
                from.y - sign * sx * edge_width,
            )
        };
        match (rounded, pos) {
            (true, -1) => {
                path.push(PathCmd::LineTo(side(inn, (nx, ny), 1.0)));
                path.push(PathCmd::QuadTo(out, side(inn, (nx1, ny1), 1.0)));
                inbound.push(PathCmd::LineTo(inn));
            }
            (true, 1) => {
                path.push(PathCmd::LineTo(out));
                // Pushed in the order they are walked back.
                inbound.push(PathCmd::QuadTo(inn, side(out, (nx, ny), -1.0)));
                inbound.push(PathCmd::LineTo(side(out, (nx1, ny1), -1.0)));
            }
            _ => {
                path.push(PathCmd::LineTo(out));
                inbound.push(PathCmd::LineTo(inn));
            }
        }
        (nx, ny) = (nx1, ny1);
    }

    let (orthx, orthy) = (edge_width * ny1, -edge_width * nx1);
    if marker_end {
        let head = arrow_head(pe, (-nx, -ny), spacing, end_size, edge_width, end_width);
        path.extend(head.map(PathCmd::LineTo));
    } else {
        path.push(PathCmd::LineTo(Point::new(
            pe.x - spacing * nx1 + orthx / 2.0,
            pe.y - spacing * ny1 + orthy / 2.0,
        )));
        path.push(PathCmd::LineTo(Point::new(
            pe.x - spacing * nx1 - orthx / 2.0,
            pe.y - spacing * ny1 - orthy / 2.0,
        )));
    }
    path.extend(inbound.into_iter().rev());
    path.push(PathCmd::Close);

    let bent = pts.len() > 2;
    let join = match (rounded, bent) {
        (true, _) => Join::Round,
        (false, true) => Join::Miter(1.42),
        (false, false) => Join::default(),
    };
    let mut parts = vec![Part::body(path).with(Pen {
        join,
        ..Pen::default()
    })];
    if bent {
        // The heads again, the low mitre limit lifted from their points.
        let pen = Pen {
            join: Join::Miter(4.0),
            ..Pen::default()
        };
        let mut restroke = |head: [Point; 5]| {
            parts.push(Part::line(polyline(&head)).with(pen));
        };
        if marker_start {
            let n = (start_nx, start_ny);
            restroke(arrow_head(
                p0,
                n,
                spacing,
                start_size,
                edge_width,
                start_width,
            ));
        }
        if marker_end {
            restroke(arrow_head(
                pe,
                (-nx, -ny),
                spacing,
                end_size,
                edge_width,
                end_width,
            ));
        }
    }
    parts
}

/// A fine polyline along the curved line through `pts` (`mxPolyline.paintCurvedLine`'s quads),
/// each quad in 4 to 64 steps of about 8 units (`mxArrowConnector.getCurvePoints`).
fn curve_points(pts: &[Point]) -> Vec<Point> {
    let n = pts.len();
    let mut result = vec![pts[0]];
    let mut p0 = pts[0];
    for i in 1..n - 1 {
        let pc = pts[i];
        let pe = match i < n - 2 {
            true => Point::new(
                (pts[i].x + pts[i + 1].x) / 2.0,
                (pts[i].y + pts[i + 1].y) / 2.0,
            ),
            false => pts[i + 1],
        };
        let len = p0.distance(pc) + pc.distance(pe);
        let steps = (len / 8.0).ceil().clamp(4.0, 64.0) as usize;
        for j in 1..=steps {
            let u = j as f64 / steps as f64;
            let iu = 1.0 - u;
            result.push(Point::new(
                iu * iu * p0.x + 2.0 * iu * u * pc.x + u * u * pe.x,
                iu * iu * p0.y + 2.0 * iu * u * pc.y + u * u * pe.y,
            ));
        }
        p0 = pe;
    }
    result
}

/// `pts` with the part within `dist` of the first (`source`) or last end replaced by the chord
/// from the end to where the curve leaves that circle, which the head is drawn along
/// (`mxArrowConnector.trimCurveForMarker`). As it was if the curve is shorter.
fn trim_curve(pts: &[Point], dist: f64, source: bool) -> Vec<Point> {
    let n = pts.len();
    let pc = if source { pts[0] } else { pts[n - 1] };
    // Between the outer point `p0` and the inner `p1`, `dist` from the end.
    let cut = |p0: Point, p1: Point| {
        let (dx, dy) = (p1.x - p0.x, p1.y - p0.y);
        let (fx, fy) = (p0.x - pc.x, p0.y - pc.y);
        let a = dx * dx + dy * dy;
        let b = 2.0 * (fx * dx + fy * dy);
        let c = fx * fx + fy * fy - dist * dist;
        let disc = b * b - 4.0 * a * c;
        if a == 0.0 || disc < 0.0 {
            return p0;
        }
        let t = ((-b - disc.sqrt()) / (2.0 * a)).clamp(0.0, 1.0);
        Point::new(p0.x + t * dx, p0.y + t * dy)
    };
    let beyond = |p: Point| p.distance(pc) >= dist;
    if source {
        if let Some(i) = (1..n - 1).find(|&i| beyond(pts[i])) {
            let mut result = vec![pc, cut(pts[i], pts[i - 1])];
            result.extend_from_slice(&pts[i..]);
            return result;
        }
    } else if let Some(i) = (1..n - 1).rev().find(|&i| beyond(pts[i])) {
        let mut result = pts[..=i].to_vec();
        result.extend([cut(pts[i], pts[i + 1]), pc]);
        return result;
    }
    pts.to_vec()
}

/// A flex arrow's head at `pt`, `n` pointing from `pt` into the band
/// (`mxArrowConnector.paintMarker`, mxArrowConnector.js 424-443): out from the band's side to the
/// head's width, to the tip, and back in to the other side.
fn arrow_head(
    pt: Point,
    (nx, ny): (f64, f64),
    spacing: f64,
    size: f64,
    edge_width: f64,
    arrow_width: f64,
) -> [Point; 5] {
    let (orthx, orthy) = (edge_width * ny / 2.0, -edge_width * nx / 2.0);
    // `orth / widthArrowRatio` in the JS, without dividing by a zero-width band.
    let (wingx, wingy) = (arrow_width * ny / 2.0, -arrow_width * nx / 2.0);
    let (spacex, spacey) = ((spacing + size) * nx, (spacing + size) * ny);
    [
        Point::new(pt.x - orthx + spacex, pt.y - orthy + spacey),
        Point::new(pt.x - wingx + spacex, pt.y - wingy + spacey),
        Point::new(pt.x + spacing * nx, pt.y + spacing * ny),
        Point::new(pt.x + wingx + spacex, pt.y + wingy + spacey),
        Point::new(pt.x + orthx + spacex, pt.y + orthy + spacey),
    ]
}

/// `note`: a sheet with its top-right corner folded down by `size` (`NoteShape`, Shapes.js
/// 758-812): the outline, the fold shaded by `darkOpacity`, then the fold stroked over it.
pub(super) fn note(b: Rect, style: &Resolved) -> Vec<Part> {
    let s = style.num("size", 30.0).min(b.h).min(b.w).max(0.0);
    let (w, h) = (b.w, b.h);
    let p = |x: f64, y: f64| Point::new(b.x + x, b.y + y);
    let mut parts = vec![Part::body(vec![
        PathCmd::MoveTo(p(0.0, 0.0)),
        PathCmd::LineTo(p(w - s, 0.0)),
        PathCmd::LineTo(p(w, s)),
        PathCmd::LineTo(p(w, h)),
        PathCmd::LineTo(p(0.0, h)),
        PathCmd::LineTo(p(0.0, 0.0)),
        PathCmd::Close,
    ])];
    let fold = [p(w - s, 0.0), p(w - s, s), p(w, s)];
    parts.extend(shade(&fold, style, "darkOpacity"));
    parts.push(Part::line(polyline(&fold)));
    parts
}

/// The closed outline `pts` shaded by the style's `key` (`darkOpacity`), none when it is 0.
fn shade(pts: &[Point], style: &Resolved, key: &str) -> Option<Part> {
    let op = style.num(key, 0.0).clamp(-1.0, 1.0);
    let mut path = polyline(pts);
    path.push(PathCmd::Close);
    (op != 0.0).then(|| Part::filled(path, Fill::Shade(op)))
}

/// `cylinder3`: a can whose top and bottom are half ellipses `size` high (`CylinderShape3`,
/// Shapes.js 921-982). With `lid` (the default) the body's top is the rim's back half and its
/// front half is stroked over the body; without, the top is open and only the front half shows.
/// Each `arcTo` is a quarter ellipse, drawn with [`quarter`].
pub(super) fn cylinder(b: Rect, style: &Resolved) -> Vec<Part> {
    let size = style.num("size", 15.0).min(b.h * 0.5).max(0.0);
    if size == 0.0 {
        return vec![Part::body(rect(b))];
    }
    let (w, h) = (b.w, b.h);
    let p = |x: f64, y: f64| Point::new(b.x + x, b.y + y);
    let lid = style.flag("lid", true);
    let mut body = if lid {
        vec![
            PathCmd::MoveTo(p(0.0, size)),
            quarter(p(0.0, size), p(0.0, 0.0), p(w / 2.0, 0.0)),
            quarter(p(w / 2.0, 0.0), p(w, 0.0), p(w, size)),
        ]
    } else {
        vec![
            PathCmd::MoveTo(p(0.0, 0.0)),
            quarter(p(0.0, 0.0), p(0.0, size), p(w / 2.0, size)),
            quarter(p(w / 2.0, size), p(w, size), p(w, 0.0)),
        ]
    };
    body.extend([
        PathCmd::LineTo(p(w, h - size)),
        quarter(p(w, h - size), p(w, h), p(w / 2.0, h)),
        quarter(p(w / 2.0, h), p(0.0, h), p(0.0, h - size)),
        PathCmd::Close,
    ]);
    let mut parts = vec![Part::body(body)];
    if lid {
        parts.push(Part::line(vec![
            PathCmd::MoveTo(p(w, size)),
            quarter(p(w, size), p(w, 2.0 * size), p(w / 2.0, 2.0 * size)),
            quarter(p(w / 2.0, 2.0 * size), p(0.0, 2.0 * size), p(0.0, size)),
        ]));
    }
    parts
}

/// `curlyBracket`: an open `{` with its tip on the left edge and its spine `size` of the width
/// in (`CurlyBracketShape`, Shapes.js 1638-1658, painted by `mxActor.paintVertexShape`,
/// mxActor.js 64-70). It has no fill.
pub(super) fn curly_bracket(b: Rect, style: &Resolved) -> Vec<Part> {
    let s = b.w * style.num("size", 0.5).clamp(0.0, 1.0);
    let (w, h) = (b.w, b.h);
    let arc = style.num("arcSize", LINE_ARCSIZE) / 2.0;
    let pts = [
        (w, 0.0),
        (s, 0.0),
        (s, h / 2.0),
        (0.0, h / 2.0),
        (s, h / 2.0),
        (s, h),
        (w, h),
    ]
    .map(|(x, y)| Point::new(b.x + x, b.y + y));
    vec![Part::line(add_points(
        &pts,
        style.flag("rounded", false),
        arc,
        false,
    ))]
}

/// `process`: a rectangle with a bar `size` of the width in at either side (`ProcessShape`,
/// Shapes.js 1969-2057).
pub(super) fn process(b: Rect, style: &Resolved) -> Vec<Part> {
    // Whole units, as draw.io keeps the inner lines crisp.
    let i = process_inset(b, style, false).round();
    let p = |x: f64, y: f64| Point::new(b.x + x, b.y + y);
    let mut bars = polyline(&[p(i, 0.0), p(i, b.h)]);
    bars.extend(polyline(&[p(b.w - i, 0.0), p(b.w - i, b.h)]));
    vec![Part::body(rectangle(b, style)), Part::line(bars)]
}

/// How far a process's bars are in: `size` of the width (page units with `fixedSize`), and at
/// least a rounded corner.
fn process_inset(b: Rect, style: &Resolved, label: bool) -> f64 {
    let (w, h) = (b.w, b.h);
    let fixed = style.flag("fixedSize", false);
    let mut inset = Inset::PROCESS.length(w, style);
    // The label keeps a fixed bar's width alone (Shapes.js 1998-2012).
    if style.flag("rounded", false) && !(label && fixed) {
        let f = style.num("arcSize", RECTANGLE_ROUNDING_FACTOR * 100.0) / 100.0;
        inset = inset.max((w * f).min(h * f));
    }
    inset
}

/// A process's label keeps between its bars, when it runs along them.
pub(super) fn process_label(rect: Rect, style: &Resolved) -> Rect {
    let along = !Direction::of(style).vertical();
    if style.flag("horizontal", true) != along {
        return rect;
    }
    let i = process_inset(rect, style, true);
    Rect::new(
        rect.x + i.round(),
        rect.y,
        rect.w - (2.0 * i).round(),
        rect.h,
    )
}

/// `parallelogram`: leaning right by `size` of the width (`ParallelogramShape`, Shapes.js
/// 1578-1605).
pub(super) fn parallelogram(b: Rect, style: &Resolved) -> Vec<Part> {
    let (w, h) = (b.w, b.h);
    let dx = Inset::PARALLELOGRAM.length(w, style);
    let pts = [(0.0, h), (dx, 0.0), (w, 0.0), (w - dx, h)];
    vec![Part::body(polygon(b, style, &pts, &[]))]
}

/// `trapezoid`: its top `size` of the width shorter at each end (`TrapezoidShape`, Shapes.js
/// 1608-1635).
pub(super) fn trapezoid(b: Rect, style: &Resolved) -> Vec<Part> {
    let (w, h) = (b.w, b.h);
    let dx = Inset::TRAPEZOID.length(w, style);
    let pts = [(0.0, h), (dx, 0.0), (w - dx, 0.0), (w, h)];
    vec![Part::body(polygon(b, style, &pts, &[]))]
}

/// `step`: a chevron, `size` of the width deep (`StepShape`, Shapes.js 2283-2310).
pub(super) fn step(b: Rect, style: &Resolved) -> Vec<Part> {
    let (w, h) = (b.w, b.h);
    let s = Inset::STEP.length(w, style);
    let pts = [
        (0.0, 0.0),
        (w - s, 0.0),
        (w, h / 2.0),
        (w - s, h),
        (0.0, h),
        (s, h / 2.0),
    ];
    vec![Part::body(polygon(b, style, &pts, &[]))]
}

/// `hexagon`: pointed left and right, its corners `size` of the width in (draw.io's
/// `HexagonShape`, Shapes.js 2313-2338, in place of mxGraph's `mxHexagon`).
pub(super) fn hexagon(b: Rect, style: &Resolved) -> Vec<Part> {
    let (w, h) = (b.w, b.h);
    let s = Inset::HEXAGON.length(w, style);
    let pts = [
        (s, 0.0),
        (w - s, 0.0),
        (w, h / 2.0),
        (w - s, h),
        (s, h),
        (0.0, h / 2.0),
    ];
    vec![Part::body(polygon(b, style, &pts, &[]))]
}

/// `document`: a sheet whose foot is a wave `size` of the height deep (`DocumentShape`,
/// Shapes.js 1424-1459).
pub(super) fn document(b: Rect, style: &Resolved) -> Vec<Part> {
    let (w, h) = (b.w, b.h);
    let dy = h * style.num("size", 0.3).clamp(0.0, 1.0);
    let fy = 1.4;
    let p = |x: f64, y: f64| Point::new(b.x + x, b.y + y);
    vec![Part::body(vec![
        PathCmd::MoveTo(p(0.0, 0.0)),
        PathCmd::LineTo(p(w, 0.0)),
        PathCmd::LineTo(p(w, h - dy / 2.0)),
        PathCmd::QuadTo(p(w * 3.0 / 4.0, h - dy * fy), p(w / 2.0, h - dy / 2.0)),
        PathCmd::QuadTo(p(w / 4.0, h - dy * (1.0 - fy)), p(0.0, h - dy / 2.0)),
        PathCmd::LineTo(p(0.0, dy / 2.0)),
        PathCmd::Close,
    ])]
}

/// With `boundedLbl=1` a document's label keeps above its wave.
pub(super) fn document_margins(rect: Rect, style: &Resolved) -> Margins {
    Margins {
        bottom: style.num("size", 0.3) * rect.h,
        ..Margins::default()
    }
}

/// `internalStorage`: a rectangle with a line `dy` below its top and one `dx` in from its left
/// (`InternalStorageShape`, Shapes.js 4059-4103).
pub(super) fn internal_storage(b: Rect, style: &Resolved) -> Vec<Part> {
    let (w, h) = (b.w, b.h);
    let round = match style.flag("rounded", false) {
        true => {
            let f = style.num("arcSize", RECTANGLE_ROUNDING_FACTOR * 100.0) / 100.0;
            (w * f).min(h * f).max(0.0)
        }
        false => 0.0,
    };
    let dx = style.num("dx", 20.0).min(w).max(round);
    let dy = style.num("dy", 20.0).min(h).max(round);
    let p = |x: f64, y: f64| Point::new(b.x + x, b.y + y);
    vec![
        Part::body(rectangle(b, style)),
        Part::line(polyline(&[p(0.0, dy), p(w, dy)])),
        Part::line(polyline(&[p(dx, 0.0), p(dx, h)])),
    ]
}

/// `cube`: a box seen from above and the left, its top and left sides `size` deep and shaded by
/// `darkOpacity` and `darkOpacity2` (`CubeShape`, Shapes.js 460-545).
pub(super) fn cube(b: Rect, style: &Resolved) -> Vec<Part> {
    let (w, h) = (b.w, b.h);
    let s = style.num("size", 20.0).min(w.min(h)).max(0.0);
    let p = |x: f64, y: f64| Point::new(b.x + x, b.y + y);
    let body = [
        p(0.0, 0.0),
        p(w - s, 0.0),
        p(w, s),
        p(w, h),
        p(s, h),
        p(0.0, h - s),
        p(0.0, 0.0),
    ];
    let mut outline = polyline(&body);
    outline.push(PathCmd::Close);
    let mut parts = vec![Part::body(outline)];
    let top = [p(0.0, 0.0), p(w - s, 0.0), p(w, s), p(s, s)];
    let side = [p(0.0, 0.0), p(s, s), p(s, h), p(0.0, h - s)];
    parts.extend(shade(&top, style, "darkOpacity"));
    parts.extend(shade(&side, style, "darkOpacity2"));
    let mut edges = polyline(&[p(s, h), p(s, s), p(0.0, 0.0)]);
    edges.extend(polyline(&[p(s, s), p(w, s)]));
    parts.push(Part::line(edges));
    parts
}

/// With `boundedLbl=1` a cube's label keeps off its top and left sides.
pub(super) fn cube_margins(style: &Resolved) -> Margins {
    let s = style.num("size", 20.0);
    Margins {
        left: s,
        top: s,
        ..Margins::default()
    }
}

/// `tape`: a band whose top and bottom are waves `size` of the height deep (`TapeShape`,
/// Shapes.js 1369-1421).
pub(super) fn tape(b: Rect, style: &Resolved) -> Vec<Part> {
    let (w, h) = (b.w, b.h);
    let dy = h * style.num("size", 0.4).clamp(0.0, 1.0);
    let fy = 1.4;
    let p = |x: f64, y: f64| Point::new(b.x + x, b.y + y);
    vec![Part::body(vec![
        PathCmd::MoveTo(p(0.0, dy / 2.0)),
        PathCmd::QuadTo(p(w / 4.0, dy * fy), p(w / 2.0, dy / 2.0)),
        PathCmd::QuadTo(p(w * 3.0 / 4.0, dy * (1.0 - fy)), p(w, dy / 2.0)),
        PathCmd::LineTo(p(w, h - dy / 2.0)),
        PathCmd::QuadTo(p(w * 3.0 / 4.0, h - dy * fy), p(w / 2.0, h - dy / 2.0)),
        PathCmd::QuadTo(p(w / 4.0, h - dy * (1.0 - fy)), p(0.0, h - dy / 2.0)),
        PathCmd::LineTo(p(0.0, dy / 2.0)),
        PathCmd::Close,
    ])]
}

/// With `boundedLbl=1` a tape's label keeps between its waves (Shapes.js 1394-1419).
pub(super) fn tape_label(rect: Rect, style: &Resolved) -> Rect {
    if !style.flag("boundedLbl", false) {
        return rect;
    }
    let size = style.num("size", 0.4);
    match Direction::of(style).vertical() {
        false => {
            let dy = rect.h * size;
            Rect::new(rect.x, rect.y + dy, rect.w, rect.h - 2.0 * dy)
        }
        true => {
            let dx = rect.w * size;
            Rect::new(rect.x + dx, rect.y, rect.w - 2.0 * dx, rect.h)
        }
    }
}

/// `card`: its top-left corner cut off `size` deep (`CardShape`, Shapes.js 1343-1366).
pub(super) fn card(b: Rect, style: &Resolved) -> Vec<Part> {
    let (w, h) = (b.w, b.h);
    let s = style.num("size", 30.0).min(w.min(h)).max(0.0);
    let pts = [(s, 0.0), (w, 0.0), (w, h), (0.0, h), (0.0, s)];
    vec![Part::body(polygon(b, style, &pts, &[]))]
}

/// `callout`: a box over a tail `size` high whose base starts `position` of the width along,
/// `base` wide, and whose tip is `position2` along (`CalloutShape`, Shapes.js 2081-2121); the tip
/// stays sharp when the corners are rounded.
pub(super) fn callout(b: Rect, style: &Resolved) -> Vec<Part> {
    let (w, h) = (b.w, b.h);
    let s = style.num("size", 30.0).min(h).max(0.0);
    let dx = w * style.num("position", 0.5).clamp(0.0, 1.0);
    let dx2 = w * style.num("position2", 0.5).clamp(0.0, 1.0);
    let base = style.num("base", 20.0).min(w).max(0.0);
    let pts = [
        (0.0, 0.0),
        (w, 0.0),
        (w, h - s),
        (w.min(dx + base), h - s),
        (dx2, h),
        (dx.max(0.0), h - s),
        (0.0, h - s),
    ];
    vec![Part::body(polygon(b, style, &pts, &[4]))]
}

/// A callout's label keeps above its tail, `boundedLbl` or not.
pub(super) fn callout_margins(style: &Resolved) -> Margins {
    Margins {
        bottom: style.num("size", 30.0),
        ..Margins::default()
    }
}

/// `wedgeCallout`: a box with a tail to a tip at `tipX`/`tipY` (in widths and heights from the
/// centre), out of the side the tip lies beyond, `base` wide; no tail while the tip is inside
/// (`WedgeCalloutShape`, Shapes.js 2124-2280).
pub(super) fn wedge_callout(b: Rect, style: &Resolved) -> Vec<Part> {
    let (w, h) = (b.w, b.h);
    let rounded = style.flag("rounded", false);
    // Kept within a hundred times the size, so the box around it stays finite.
    let tx = style.num("tipX", -0.25).clamp(-100.0, 100.0);
    let ty = style.num("tipY", 1.0).clamp(-100.0, 100.0);
    let (dx, dy) = (tx * w, ty * h);
    let mut pts = vec![(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)];
    let mut exclude = Vec::new();
    if dx.abs() > w / 2.0 || dy.abs() > h / 2.0 {
        let base = style.num("base", 20.0).max(0.0);
        let arc = if rounded {
            style.num("arcSize", LINE_ARCSIZE) / 2.0
        } else {
            0.0
        };
        let tip = (w / 2.0 + dx, h / 2.0 + dy);
        let (tail, at) = if dx.abs() * h >= dy.abs() * w && dx != 0.0 {
            // Out of the left or right side.
            let inset = arc.min(h / 2.0);
            let hb = base.min(h - 2.0 * inset).max(0.0) / 2.0;
            let ey = (h / 2.0 + dy * (w / 2.0) / dx.abs())
                .min(h - inset - hb)
                .max(inset + hb);
            match dx > 0.0 {
                true => ([(w, ey - hb), tip, (w, ey + hb)], 2),
                false => ([(0.0, ey + hb), tip, (0.0, ey - hb)], 4),
            }
        } else {
            // Out of the top or bottom.
            let inset = arc.min(w / 2.0);
            let hb = base.min(w - 2.0 * inset).max(0.0) / 2.0;
            let ex = (w / 2.0 + dx * (h / 2.0) / dy.abs())
                .min(w - inset - hb)
                .max(inset + hb);
            match dy > 0.0 {
                true => ([(ex + hb, h), tip, (ex - hb, h)], 3),
                false => ([(ex - hb, 0.0), tip, (ex + hb, 0.0)], 1),
            }
        };
        pts.splice(at..at, tail);
        exclude = vec![at, at + 1, at + 2];
    }
    vec![Part::body(polygon(b, style, &pts, &exclude))]
}

/// `umlActor`: a stick figure, its head filled (`UmlActorShape`, Shapes.js 2642-2678).
pub(super) fn uml_actor(b: Rect) -> Vec<Part> {
    let (w, h) = (b.w, b.h);
    let p = |x: f64, y: f64| Point::new(b.x + x, b.y + y);
    let head = Rect::new(b.x + w / 4.0, b.y, w / 2.0, h / 4.0);
    let (neck, hips, arms) = (
        p(w / 2.0, h / 4.0),
        p(w / 2.0, 2.0 * h / 3.0),
        p(w / 2.0, h / 3.0),
    );
    let mut limbs = polyline(&[neck, hips]);
    limbs.extend(polyline(&[arms, p(0.0, h / 3.0)]));
    limbs.extend(polyline(&[arms, p(w, h / 3.0)]));
    limbs.extend(polyline(&[hips, p(0.0, h)]));
    limbs.extend(polyline(&[hips, p(w, h)]));
    vec![Part::body(ellipse(head)), Part::line(limbs)]
}

/// `or`: a logic gate's OR outline, flat at the left (`OrShape`, Shapes.js 4289-4305).
pub(super) fn or(b: Rect) -> Vec<Part> {
    let (w, h) = (b.w, b.h);
    let p = |x: f64, y: f64| Point::new(b.x + x, b.y + y);
    vec![Part::body(vec![
        PathCmd::MoveTo(p(0.0, 0.0)),
        PathCmd::QuadTo(p(w, 0.0), p(w, h / 2.0)),
        PathCmd::QuadTo(p(w, h), p(0.0, h)),
        PathCmd::Close,
    ])]
}

/// `xor`: [`or`] with its left side bowed in (`XorShape`, Shapes.js 4308-4325).
pub(super) fn xor(b: Rect) -> Vec<Part> {
    let (w, h) = (b.w, b.h);
    let p = |x: f64, y: f64| Point::new(b.x + x, b.y + y);
    vec![Part::body(vec![
        PathCmd::MoveTo(p(0.0, 0.0)),
        PathCmd::QuadTo(p(w, 0.0), p(w, h / 2.0)),
        PathCmd::QuadTo(p(w, h), p(0.0, h)),
        PathCmd::QuadTo(p(w / 2.0, h / 2.0), p(0.0, 0.0)),
        PathCmd::Close,
    ])]
}

/// `dataStorage`: a drum lying on its side, its ends bowed left `size` of the width
/// (`DataStorageShape`, Shapes.js 4260-4286).
pub(super) fn data_storage(b: Rect, style: &Resolved) -> Vec<Part> {
    let (w, h) = (b.w, b.h);
    let s = Inset::DATA_STORAGE.length(w, style);
    let p = |x: f64, y: f64| Point::new(b.x + x, b.y + y);
    vec![Part::body(vec![
        PathCmd::MoveTo(p(s, 0.0)),
        PathCmd::LineTo(p(w, 0.0)),
        PathCmd::QuadTo(p(w - s * 2.0, h / 2.0), p(w, h)),
        PathCmd::LineTo(p(s, h)),
        PathCmd::QuadTo(p(s - s * 2.0, h / 2.0), p(s, 0.0)),
        PathCmd::Close,
    ])]
}

/// `message`: an envelope, its flap stroked over the box (`MessageShape`, Shapes.js 2613-2639,
/// painted by `mxCylinder.paintVertexShape`).
pub(super) fn message(b: Rect) -> Vec<Part> {
    let p = |x: f64, y: f64| Point::new(b.x + x, b.y + y);
    let flap = [p(0.0, 0.0), p(b.w / 2.0, b.h / 2.0), p(b.w, 0.0)];
    vec![Part::body(rect(b)), Part::line(polyline(&flap))]
}

/// With `boundedLbl=1` a `cylinder3`'s label keeps below its lid and above its foot
/// (Shapes.js 1489-1504).
pub(super) fn cylinder_margins(rect: Rect, style: &Resolved) -> Margins {
    let mut size = style.num("size", 15.0);
    if !style.flag("lid", true) {
        size /= 2.0;
    }
    Margins {
        top: rect.h.min(size * 2.0),
        bottom: (size * 0.3).max(0.0),
        ..Margins::default()
    }
}

/// `partialRectangle`: a filled box stroked only along the sides `top`, `right`, `bottom` and
/// `left` leave on, all by default, capped square so that two sides meet on a full corner
/// (`PartialRectangleShape`, Shapes.js 5248-5340), as ER tables draw their rows.
// ponytail: a table cell's grid lines drawn back over its fill (`paintTableCellLines`) are not
// drawn; tables are not ported.
pub(super) fn partial_rectangle(b: Rect, style: &Resolved) -> Vec<Part> {
    let side = |key: &str| style.get(key).is_none_or(|v| v == "1");
    let corners = [
        Point::new(b.x, b.y),
        Point::new(b.right(), b.y),
        Point::new(b.right(), b.bottom()),
        Point::new(b.x, b.bottom()),
    ];
    // Each side on draws a line from the corner before it; one off moves on.
    let mut sides = vec![PathCmd::MoveTo(corners[0])];
    for (i, key) in ["top", "right", "bottom", "left"].into_iter().enumerate() {
        let to = corners[(i + 1) % 4];
        sides.push(match side(key) {
            true => PathCmd::LineTo(to),
            false => PathCmd::MoveTo(to),
        });
    }
    let square = Pen {
        cap: Cap::Square,
        ..Pen::default()
    };
    vec![
        Part::filled(rect(b), Fill::Cell),
        Part::line(sides).with(square),
    ]
}

/// How `mxgraph.basic.rect` cuts a corner.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Cut {
    Square,
    Rounded,
    Snip,
    InvRound,
    Fold,
}

impl Cut {
    /// The corner's own style `key`, or `rectStyle` where it says `default`.
    fn of(style: &Resolved, key: &str) -> Cut {
        let name = match style.get(key) {
            None | Some("default") => style.get("rectStyle"),
            own => own,
        };
        match name {
            Some("rounded") => Cut::Rounded,
            Some("snip") => Cut::Snip,
            Some("invRound") => Cut::InvRound,
            Some("fold") => Cut::Fold,
            _ => Cut::Square,
        }
    }
}

/// `mxgraph.basic.rect`: a box whose corners are each square, rounded, snipped, rounded inwards
/// or folded `size` deep, as `rectStyle` or the corner's own `topLeftStyle`, `topRightStyle`,
/// `bottomRightStyle` or `bottomLeftStyle` says, stroked only along the sides `top`, `right`,
/// `bottom` and `left` leave on (`mxShapeBasicRect2`, Shapes.js 4770-6261). A corner beside a
/// side left off stays square, so each run of sides is one line joined through its corners.
/// A second outline runs `indent` inside the first with corners of its own, the other way round:
/// stroked with `rectOutline=double`, filled with the inside colour `fillColor2`, and with
/// `frame` closing the band between the two, which is then the whole shape.
// ponytail: the inside's gradient (`gradientColor2`, `gradientDirection2`) is not drawn.
pub(super) fn basic_rect(b: Rect, style: &Resolved) -> Vec<Part> {
    let (w, h) = (b.w, b.h);
    let absolute = style.flag("absoluteCornerSize", true);
    let size = super::basic::within(style, "size", 10.0, w);
    let size = match absolute {
        true => size.min(w.min(h) * 0.5),
        false => size.min(50.0) * w.min(h) / 100.0,
    };
    let indent = super::basic::within(style, "indent", 2.0, w);
    let indent = match absolute {
        true => indent,
        false => indent.min(50.0) * w.min(h) / 100.0,
    };
    let i = indent.min(w.min(h) * 0.5 - size);
    let on = ["top", "right", "bottom", "left"].map(|side| style.flag(side, true));
    if !on.contains(&true) {
        return Vec::new();
    }
    let outline = style.get("rectOutline");
    let (double, frame) = (outline == Some("double"), outline == Some("frame"));
    // Corner `k` (top-left, then clockwise) joins side `k - 1` to side `k`.
    let before = |k: usize| (k + 3) % 4;
    let keys = [
        "topLeftStyle",
        "topRightStyle",
        "bottomRightStyle",
        "bottomLeftStyle",
    ];
    let cut: [Cut; 4] = std::array::from_fn(|k| match on[before(k)] && on[k] {
        true => Cut::of(style, keys[k]),
        false => Cut::Square,
    });
    // The point `a` along the side leaving corner `k` and `d` back along the side reaching it.
    let at = |k: usize, a: f64, d: f64| match k {
        0 => Point::new(b.x + a, b.y + d),
        1 => Point::new(b.right() - d, b.y + a),
        2 => Point::new(b.right() - a, b.bottom() - d),
        _ => Point::new(b.x + d, b.bottom() - a),
    };
    let start = |k: usize| match cut[k] {
        Cut::Square => at(k, 0.0, 0.0),
        _ => at(k, 0.0, size),
    };
    let turn = |k: usize| {
        let (from, to) = (at(k, 0.0, size), at(k, size, 0.0));
        match cut[k] {
            Cut::Square => None,
            Cut::Rounded => Some(quarter(from, at(k, 0.0, 0.0), to)),
            Cut::InvRound => Some(quarter(from, at(k, size, size), to)),
            Cut::Snip | Cut::Fold => Some(PathCmd::LineTo(to)),
        }
    };
    // The inner outline reaches corner `k` along side `k`, `i` inside it, and leaves it along
    // side `k - 1`, each as far from the corner as its cut says (`paint…Inner`, Shapes.js
    // 5815-6225). By a side left off it runs out to the box's edge.
    let deep = |k: usize| match cut[k] {
        Cut::Square => None,
        Cut::Rounded | Cut::Snip => Some(size + i * 0.5),
        Cut::InvRound | Cut::Fold => Some(size + i),
    };
    let reach = |k: usize| match deep(k) {
        Some(d) => at(k, d, i),
        None => at(
            k,
            if on[before(k)] { i } else { 0.0 },
            if on[k] { i } else { 0.0 },
        ),
    };
    let leave = |k: usize| deep(k).map_or_else(|| reach(k), |d| at(k, i, d));
    let inner_turn = |k: usize| -> Vec<PathCmd> {
        let (from, to) = (reach(k), leave(k));
        match cut[k] {
            Cut::Square => Vec::new(),
            Cut::Rounded => vec![quarter(from, at(k, i, i), to)],
            Cut::Snip => vec![PathCmd::LineTo(to)],
            Cut::InvRound => arc_to_curves(from, size + i, size + i, 0.0, false, true, to),
            Cut::Fold => vec![
                PathCmd::LineTo(at(k, size + i, size + i)),
                PathCmd::LineTo(to),
            ],
        }
    };
    // The inner outline from corner `from`, where it has reached it, back to corner `to` through
    // the corners between, and once round when the two are one.
    let inner_back = |from: usize, to: usize| {
        let mut path = inner_turn(from);
        let mut k = from;
        loop {
            k = before(k);
            path.push(PathCmd::LineTo(reach(k)));
            if k == to {
                return path;
            }
            path.extend(inner_turn(k));
        }
    };
    let mut body = vec![PathCmd::MoveTo(start(0))];
    for k in 0..4 {
        body.extend(turn(k));
        body.push(PathCmd::LineTo(start((k + 1) % 4)));
    }
    body.push(PathCmd::Close);
    let mut parts = Vec::new();
    let inside = style.color("fillColor2").filter(|_| !frame);
    if on == [true; 4] && !double && !frame && inside.is_none() {
        parts.push(Part::body(body));
    } else {
        let mut lines = Vec::new();
        if on == [true; 4] {
            lines.extend(body.iter().copied());
            if double || frame {
                lines.push(PathCmd::MoveTo(reach(3)));
                lines.extend(inner_back(3, 3));
                lines.push(PathCmd::Close);
            }
        }
        // Each run of sides on starts at the corner after one left off, and its inner line comes
        // back from where it ends.
        for k in (0..4).filter(|&k| !on[before(k)] && on[k]) {
            lines.push(PathCmd::MoveTo(start(k)));
            let mut j = k;
            while on[j] {
                j = (j + 1) % 4;
                lines.push(PathCmd::LineTo(start(j)));
                lines.extend(turn(j));
            }
            if double || frame {
                lines.push(match frame {
                    true => PathCmd::LineTo(reach(j)),
                    false => PathCmd::MoveTo(reach(j)),
                });
                lines.extend(inner_back(j, k));
            }
            if frame {
                lines.push(PathCmd::Close);
            }
        }
        if !frame {
            parts.push(Part::filled(body, Fill::Cell));
        }
        if let Some(colour) = inside {
            // From the top-left corner, or `i` along the top when the top is off, as draw.io
            // starts it even with the left off too.
            let first = match on[0] {
                true => reach(0),
                false => at(0, i, 0.0),
            };
            let mut path = vec![PathCmd::MoveTo(first)];
            path.extend(inner_back(0, 0));
            path.push(PathCmd::Close);
            parts.push(Part::filled(path, Fill::Own(colour)));
        }
        parts.push(match frame {
            true => Part::body(lines),
            false => Part::line(lines),
        });
    }
    let folds: Vec<PathCmd> = (0..4)
        .filter(|&k| cut[k] == Cut::Fold)
        .flat_map(|k| {
            [
                PathCmd::MoveTo(at(k, 0.0, size)),
                PathCmd::LineTo(at(k, size, size)),
                PathCmd::LineTo(at(k, size, 0.0)),
            ]
        })
        .collect();
    if !folds.is_empty() {
        parts.push(Part::line(folds));
    }
    parts
}

/// `folder`: a box with a tab `tabWidth` by `tabHeight` on its top, at the right unless
/// `tabPosition=left`, and a small triangle under the tab with `folderSymbol=triangle`
/// (`FolderShape`, Shapes.js 1006-1107). Rounded, its corners are `arcSize` of the shorter side
/// (units with `absoluteArcSize`).
pub(super) fn folder(b: Rect, style: &Resolved) -> Vec<Part> {
    let (w, h) = (b.w, b.h);
    let tab_h = style.num("tabHeight", 20.0).min(h).max(0.0);
    let arc = folder_arc(w, h, tab_h, style);
    let tab_w = style
        .num("tabWidth", 60.0)
        .min(w)
        .max(0.0)
        .max(arc)
        .min(w - arc);
    let r = if style.flag("rounded", false) {
        arc
    } else {
        0.0
    };
    let p = |x: f64, y: f64| Point::new(b.x + x, b.y + y);
    let mut path = match style.get("tabPosition") {
        Some("left") => polyline(&[p(r, tab_h), p(r, 0.0), p(tab_w, 0.0), p(tab_w, tab_h)]),
        _ => polyline(&[
            p(w - tab_w, tab_h),
            p(w - tab_w, 0.0),
            p(w - r, 0.0),
            p(w - r, tab_h),
        ]),
    };
    if r > 0.0 {
        path.extend([
            PathCmd::MoveTo(p(0.0, r + tab_h)),
            quarter(p(0.0, r + tab_h), p(0.0, tab_h), p(r, tab_h)),
            PathCmd::LineTo(p(w - r, tab_h)),
            quarter(p(w - r, tab_h), p(w, tab_h), p(w, r + tab_h)),
            PathCmd::LineTo(p(w, h - r)),
            quarter(p(w, h - r), p(w, h), p(w - r, h)),
            PathCmd::LineTo(p(r, h)),
            quarter(p(r, h), p(0.0, h), p(0.0, h - r)),
        ]);
    } else {
        path.extend(polyline(&[p(0.0, tab_h), p(w, tab_h), p(w, h), p(0.0, h)]));
    }
    path.push(PathCmd::Close);
    let mut parts = vec![Part::body(path)];
    if style.get("folderSymbol") == Some("triangle") {
        let mut mark = polyline(&[
            p(w - 30.0, tab_h + 20.0),
            p(w - 20.0, tab_h + 10.0),
            p(w - 10.0, tab_h + 20.0),
        ]);
        mark.push(PathCmd::Close);
        parts.push(Part::line(mark));
    }
    parts
}

/// A folder's corner: `arcSize` (a share, 0.1 by default) of the shorter side, or units with
/// `absoluteArcSize`, within half the width and half the body.
fn folder_arc(w: f64, h: f64, tab_h: f64, style: &Resolved) -> f64 {
    let mut arc = style.num("arcSize", 0.1);
    if !style.flag("absoluteArcSize", false) {
        arc *= w.min(h);
    }
    arc.min(w * 0.5).min((h - tab_h) * 0.5)
}

/// The radius a rounded folder's corners are drawn at in `b`, below its tab.
pub(super) fn folder_radius(b: Rect, style: &Resolved) -> f64 {
    folder_arc(
        b.w,
        b.h,
        style.num("tabHeight", 20.0).min(b.h).max(0.0),
        style,
    )
}

/// With `boundedLbl=1` a folder's label keeps below the tab, or with `labelInHeader=1` in it
/// (Shapes.js 1506-1548).
pub(super) fn folder_margins(rect: Rect, style: &Resolved) -> Margins {
    let tab_h = style.num("tabHeight", 15.0);
    if !style.flag("labelInHeader", false) {
        return Margins {
            top: rect.h.min(tab_h),
            ..Margins::default()
        };
    }
    let tab_w = style.num("tabWidth", 15.0);
    let arc = match style.flag("rounded", false) {
        true => folder_arc(rect.w, rect.h, tab_h, style),
        false => 0.0,
    };
    let (beside, below) = (rect.w.min(rect.w - tab_w), rect.h.min(rect.h - tab_h));
    match style.get("tabPosition") {
        Some("left") => Margins {
            left: arc,
            top: 0.0,
            right: beside,
            bottom: below,
        },
        _ => Margins {
            left: beside,
            top: 0.0,
            right: arc,
            bottom: below,
        },
    }
}

/// `component`: UML's component box with two jetties `jettyWidth` by `jettyHeight` on its left
/// (`ComponentShape`, Shapes.js 3841-3892, painted as `mxCylinder`).
pub(super) fn component(b: Rect, style: &Resolved) -> Vec<Part> {
    let (w, h) = (b.w, b.h);
    let dx = style.num("jettyWidth", 32.0);
    let dy = style.num("jettyHeight", 12.0);
    let (x0, x1) = (dx / 2.0, dx);
    let (y0, y1) = (0.3 * h - dy / 2.0, 0.7 * h - dy / 2.0);
    let p = |x: f64, y: f64| Point::new(b.x + x, b.y + y);
    let mut body = polyline(&[
        p(x0, 0.0),
        p(w, 0.0),
        p(w, h),
        p(x0, h),
        p(x0, y1 + dy),
        p(0.0, y1 + dy),
        p(0.0, y1),
        p(x0, y1),
        p(x0, y0 + dy),
        p(0.0, y0 + dy),
        p(0.0, y0),
        p(x0, y0),
    ]);
    body.push(PathCmd::Close);
    let mut jetties = polyline(&[p(x0, y0), p(x1, y0), p(x1, y0 + dy), p(x0, y0 + dy)]);
    jetties.extend(polyline(&[
        p(x0, y1),
        p(x1, y1),
        p(x1, y1 + dy),
        p(x0, y1 + dy),
    ]));
    vec![Part::body(body), Part::line(jetties)]
}

/// `plus`: a box with a cross in it (`PlusShape`, Shapes.js 2341-2367).
pub(super) fn plus(b: Rect, style: &Resolved) -> Vec<Part> {
    let border = (b.w / 5.0).min(b.h / 5.0) + 1.0;
    let c = b.centre();
    let mut cross = polyline(&[
        Point::new(c.x, b.y + border),
        Point::new(c.x, b.bottom() - border),
    ]);
    cross.extend(polyline(&[
        Point::new(b.x + border, c.y),
        Point::new(b.right() - border, c.y),
    ]));
    vec![Part::body(rectangle(b, style)), Part::line(cross)]
}

/// `startState` and `endState`: UML's initial state, a filled disc a little inside its box, and
/// its final state, the same in a ring (`StateShape` and `StartStateShape`, Shapes.js
/// 3919-3958).
pub(super) fn state(b: Rect, ring: bool) -> Vec<Part> {
    let inset = 4.0_f64.min(b.w / 5.0).min(b.h / 5.0);
    let mut parts = Vec::new();
    if b.w > 0.0 && b.h > 0.0 {
        let disc = Rect::new(
            b.x + inset,
            b.y + inset,
            b.w - 2.0 * inset,
            b.h - 2.0 * inset,
        );
        parts.push(Part::body(ellipse(disc)));
    }
    if ring {
        parts.push(Part::line(ellipse(b)));
    }
    parts
}

/// `offPageConnector`: a box whose foot is a point `size` of the height deep
/// (`OffPageConnectorShape`, Shapes.js 4354-4373).
pub(super) fn off_page_connector(b: Rect, style: &Resolved) -> Vec<Part> {
    let (w, h) = (b.w, b.h);
    let s = h * style.num("size", 3.0 / 8.0).clamp(0.0, 1.0);
    let pts = [(0.0, 0.0), (w, 0.0), (w, h - s), (w / 2.0, h), (0.0, h - s)];
    vec![Part::body(polygon(b, style, &pts, &[]))]
}

/// `waypoint`: a dot `size` across in the stroke's colour, grown by the stroke, in a box that
/// takes clicks and is not drawn (`WaypointShape`, Shapes.js 603-624).
pub(super) fn waypoint(b: Rect, style: &Resolved) -> Vec<Part> {
    let s = (style.num("size", 6.0) - 2.0).max(0.0) + 2.0 * style.num("strokeWidth", 1.0);
    let dot = Rect::new(b.x + (b.w - s) * 0.5, b.y + (b.h - s) * 0.5, s, s);
    let ink = style.color("strokeColor").map_or(Fill::None, Fill::Own);
    vec![
        Part::filled(ellipse(dot), ink),
        Part::filled(rect(b), Fill::None),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::path_bounds;
    use crate::shapes::tests::{BOX, near, same_box, style};
    use crate::shapes::vertex;

    #[test]
    fn note_has_a_fold() {
        let parts = vertex(
            "note",
            Rect::new(0.0, 0.0, 100.0, 60.0),
            &style("shape=note;", false),
        );
        assert_eq!(parts.len(), 2);
        assert!(parts[0].fill == Fill::Cell && parts[0].stroke);
        assert!(parts[1].fill == Fill::None && parts[1].stroke);
        assert_eq!(
            parts[1].path,
            vec![
                PathCmd::MoveTo(Point::new(70.0, 0.0)),
                PathCmd::LineTo(Point::new(70.0, 30.0)),
                PathCmd::LineTo(Point::new(100.0, 30.0)),
            ]
        );
    }

    #[test]
    fn cylinder_body_spans_the_bounds() {
        let parts = vertex("cylinder3", BOX, &style("shape=cylinder3;size=10;", false));
        assert_eq!(parts.len(), 2);
        assert!(same_box(path_bounds(&parts[0].path).unwrap(), BOX));
        assert!(parts[1].fill == Fill::None && parts[1].stroke);
        let lid = path_bounds(&parts[1].path).unwrap();
        assert!(
            (lid.bottom() - (BOX.y + 20.0)).abs() < 1e-9,
            "the lid's front reaches 2·size down"
        );
        let open = vertex("cylinder3", BOX, &style("shape=cylinder3;lid=0;", false));
        assert_eq!(open.len(), 1);
    }

    #[test]
    fn curly_bracket_is_unfilled() {
        let parts = vertex("curlyBracket", BOX, &style("shape=curlyBracket;", false));
        assert_eq!(parts.len(), 1);
        assert!(parts[0].fill == Fill::None && parts[0].stroke);
        assert!(
            same_box(path_bounds(&parts[0].path).unwrap(), BOX),
            "unrounded, the tip touches the left side"
        );
    }

    #[test]
    fn flex_arrow_is_a_closed_band() {
        let pts = [Point::new(0.0, 0.0), Point::new(100.0, 0.0)];
        let parts = flex_arrow(&pts, &style("shape=flexArrow;", true), 1.0);
        assert_eq!(parts.len(), 1);
        assert!(parts[0].fill == Fill::Cell && parts[0].stroke);
        let path = &parts[0].path;
        assert!(matches!(path[0], PathCmd::MoveTo(_)));
        assert_eq!(path.last(), Some(&PathCmd::Close));
        // Band 10 wide from half a stroke in; the default end head (endArrow=classic) is
        // 10 + 20 + 1 wide with its tip half a stroke short of the end.
        let b = path_bounds(path).unwrap();
        assert!(same_box(b, Rect::new(0.5, -15.5, 99.0, 31.0)), "{b:?}");
        let bent = [
            Point::new(0.0, 0.0),
            Point::new(100.0, 0.0),
            Point::new(100.0, 100.0),
        ];
        let sharp = flex_arrow(
            &bent,
            &style("shape=flexArrow;endArrow=none;rounded=0;", true),
            1.0,
        );
        let path = &sharp[0].path;
        let on_path = |q: Point| {
            path.iter()
                .any(|c| matches!(c, PathCmd::LineTo(p) if near(*p, q)))
        };
        assert!(
            on_path(Point::new(95.0, 5.0)) && on_path(Point::new(105.0, -5.0)),
            "both sides meet on the mitre: {path:?}"
        );
        assert_eq!(
            sharp[0].pen.join,
            Join::Miter(1.42),
            "bent, it is mitred close"
        );
        // Rounded, an edge's default, the outer side bends round the corner by a quad, from
        // the inner corner's offsets along either segment.
        let round = flex_arrow(&bent, &style("shape=flexArrow;endArrow=none;", true), 1.0);
        let bend = round[0].path.iter().any(|c| {
            matches!(c, PathCmd::QuadTo(c, p)
                if near(*c, Point::new(105.0, -5.0)) && near(*p, Point::new(105.0, 5.0)))
        });
        assert!(bend, "{:?}", round[0].path);
        assert_eq!(round[0].pen.join, Join::Round);
        // With its head, bent, the head is stroked again at the usual mitre.
        let headed = flex_arrow(&bent, &style("shape=flexArrow;", true), 1.0);
        assert_eq!(headed.len(), 2);
        assert!(headed[1].fill == Fill::None && headed[1].pen.join == Join::Miter(4.0));
    }

    #[test]
    fn a_curved_flex_arrow_is_cut_where_its_heads_begin() {
        let p = Point::new;
        let line = [p(0.0, 0.0), p(10.0, 0.0), p(20.0, 0.0), p(30.0, 0.0)];
        // The last point at least 15 from the end stays; the curve goes on to 15 from it.
        assert_eq!(
            trim_curve(&line, 15.0, false),
            [p(0.0, 0.0), p(10.0, 0.0), p(15.0, 0.0), p(30.0, 0.0)]
        );
        assert_eq!(
            trim_curve(&line, 15.0, true),
            [p(0.0, 0.0), p(15.0, 0.0), p(20.0, 0.0), p(30.0, 0.0)]
        );
        // Each quad of the curved line in steps of about 8, at least 4.
        let curve = curve_points(&[p(0.0, 0.0), p(40.0, 0.0), p(40.0, 40.0)]);
        assert_eq!(curve.len(), 1 + 10);
        assert_eq!(curve.last(), Some(&p(40.0, 40.0)));
    }

    fn corners(path: &[PathCmd]) -> Vec<Point> {
        path.iter()
            .filter_map(|c| match c {
                PathCmd::MoveTo(p) | PathCmd::LineTo(p) => Some(*p),
                _ => None,
            })
            .collect()
    }

    const R: Rect = Rect::new(0.0, 0.0, 100.0, 50.0);

    #[test]
    fn size_is_a_share_of_the_width_or_with_fixed_size_in_units() {
        let first = |s: &str| corners(&vertex("parallelogram", R, &style(s, false))[0].path)[1];
        assert_eq!(first("shape=parallelogram;"), Point::new(20.0, 0.0));
        assert_eq!(
            first("shape=parallelogram;size=0.3;"),
            Point::new(30.0, 0.0)
        );
        let fixed = "shape=parallelogram;fixedSize=1;size=12;";
        assert_eq!(first(fixed), Point::new(12.0, 0.0));
        let trapezoid =
            corners(&vertex("trapezoid", R, &style("shape=trapezoid;size=0.9;", false))[0].path);
        assert_eq!(
            trapezoid[2],
            Point::new(50.0, 0.0),
            "no more than half from each end"
        );
        let hexagon = corners(&vertex("hexagon", R, &style("shape=hexagon;", false))[0].path);
        assert_eq!(hexagon[0], Point::new(25.0, 0.0));
        let step = corners(&vertex("step", R, &style("shape=step;", false))[0].path);
        assert_eq!(step[5], Point::new(20.0, 25.0));
    }

    #[test]
    fn a_process_has_bars_its_label_keeps_between() {
        let parts = vertex("process", R, &style("shape=process;", false));
        let p = Point::new;
        assert_eq!(
            corners(&parts[1].path),
            [p(10.0, 0.0), p(10.0, 50.0), p(90.0, 0.0), p(90.0, 50.0)]
        );
        let s = style("shape=process;", false);
        assert_eq!(process_label(R, &s), Rect::new(10.0, 0.0, 80.0, 50.0));
        let across = style("shape=process;horizontal=0;", false);
        assert_eq!(process_label(R, &across), R);
    }

    #[test]
    fn a_callouts_tip_stays_sharp_and_its_label_above_the_tail() {
        let rounded = &vertex("callout", R, &style("shape=callout;rounded=1;", false))[0].path;
        assert!(
            rounded.contains(&PathCmd::LineTo(Point::new(50.0, 50.0))),
            "the tip is a corner of its own: {rounded:?}"
        );
        assert_eq!(
            rounded
                .iter()
                .filter(|c| matches!(c, PathCmd::QuadTo(..)))
                .count(),
            6
        );
        let s = style("shape=callout;", false);
        assert_eq!(
            super::super::label_bounds("callout", R, &s, false),
            Rect::new(0.0, 0.0, 100.0, 20.0)
        );
    }

    #[test]
    fn a_wedge_callouts_tail_leaves_the_side_its_tip_is_beyond() {
        let tail = |s: &str| {
            let path = &vertex("wedgeCallout", R, &style(s, false))[0].path;
            path_bounds(path).unwrap()
        };
        // The default tip is a quarter width left of the centre and a height below it.
        assert_eq!(
            tail("shape=wedgeCallout;"),
            Rect::new(0.0, 0.0, 100.0, 75.0)
        );
        assert_eq!(
            tail("shape=wedgeCallout;tipX=1;tipY=0;"),
            Rect::new(0.0, 0.0, 150.0, 50.0)
        );
        assert_eq!(
            tail("shape=wedgeCallout;tipX=0.2;tipY=0.2;"),
            R,
            "inside: no tail"
        );
    }

    #[test]
    fn a_cube_and_a_note_shade_their_sides_with_dark_opacity() {
        let s = "shape=cube;darkOpacity=0.05;darkOpacity2=-0.1;";
        let parts = vertex("cube", R, &style(s, false));
        let shades: Vec<Fill> = parts.iter().map(|p| p.fill).collect();
        assert_eq!(
            shades,
            [Fill::Cell, Fill::Shade(0.05), Fill::Shade(-0.1), Fill::None]
        );
        let plain = vertex("cube", R, &style("shape=cube;", false));
        assert_eq!(plain.len(), 2, "no shading at 0");
        let note = vertex("note", R, &style("shape=note;darkOpacity=0.05;", false));
        assert_eq!(note[1].fill, Fill::Shade(0.05));
        let s = style("shape=cube;boundedLbl=1;", false);
        assert_eq!(
            super::super::label_bounds("cube", R, &s, false),
            Rect::new(20.0, 20.0, 80.0, 30.0)
        );
    }

    #[test]
    fn a_tapes_bounded_label_keeps_between_its_waves() {
        let s = style("shape=tape;boundedLbl=1;", false);
        assert_eq!(tape_label(R, &s), Rect::new(0.0, 20.0, 100.0, 10.0));
        let s = style("shape=tape;boundedLbl=1;direction=south;", false);
        assert_eq!(tape_label(R, &s), Rect::new(40.0, 0.0, 20.0, 50.0));
    }

    #[test]
    fn the_general_palettes_outlines_fill_their_box() {
        for shape in [
            "document",
            "internalStorage",
            "folder",
            "component",
            "plus",
            "startState",
            "offPageConnector",
            "card",
            "tape",
            "or",
            "xor",
            "dataStorage",
            "message",
            "umlActor",
        ] {
            let parts = vertex(shape, R, &style(&format!("shape={shape};"), false));
            let body = path_bounds(&parts[0].path).unwrap();
            let all = parts
                .iter()
                .filter_map(|p| path_bounds(&p.path))
                .reduce(|a, b| a.union(&b))
                .unwrap();
            assert!(parts[0].fill == Fill::Cell, "{shape} has a body");
            assert!(R.grow(1e-9).contains_rect(&all), "{shape}: {all:?}");
            assert!(body.w > 0.0 && body.h > 0.0, "{shape}");
        }
    }

    #[test]
    fn a_partial_rectangle_strokes_only_the_sides_left_on() {
        let parts = vertex(
            "partialRectangle",
            R,
            &style("shape=partialRectangle;top=0;", false),
        );
        assert_eq!(parts[0].fill, Fill::Cell);
        assert!(!parts[0].stroke, "the fill is not outlined");
        let p = Point::new;
        assert_eq!(
            parts[1].path,
            [
                PathCmd::MoveTo(p(0.0, 0.0)),
                PathCmd::MoveTo(p(100.0, 0.0)),
                PathCmd::LineTo(p(100.0, 50.0)),
                PathCmd::LineTo(p(0.0, 50.0)),
                PathCmd::LineTo(p(0.0, 0.0)),
            ]
        );
        assert_eq!(
            parts[1].pen.cap,
            Cap::Square,
            "the sides meet on full corners"
        );
    }

    #[test]
    fn a_basic_rect_cuts_each_corner_as_it_says() {
        let s = style(
            "shape=mxgraph.basic.rect;rectStyle=rounded;topLeftStyle=square;\
             bottomLeftStyle=square;size=15;",
            false,
        );
        let parts = vertex("mxgraph.basic.rect", Rect::new(0.0, 0.0, 320.0, 340.0), &s);
        let p = Point::new;
        assert_eq!(parts.len(), 1);
        assert!(parts[0].fill == Fill::Cell && parts[0].stroke);
        assert_eq!(
            parts[0].path,
            [
                PathCmd::MoveTo(p(0.0, 0.0)),
                PathCmd::LineTo(p(305.0, 0.0)),
                quarter(p(305.0, 0.0), p(320.0, 0.0), p(320.0, 15.0)),
                PathCmd::LineTo(p(320.0, 325.0)),
                quarter(p(320.0, 325.0), p(320.0, 340.0), p(305.0, 340.0)),
                PathCmd::LineTo(p(0.0, 340.0)),
                PathCmd::LineTo(p(0.0, 0.0)),
                PathCmd::Close,
            ]
        );
    }

    #[test]
    fn a_basic_rect_strokes_its_sides_on_as_one_line_through_their_corners() {
        let s = style("shape=mxgraph.basic.rect;rectStyle=fold;bottom=0;", false);
        let parts = vertex("mxgraph.basic.rect", R, &s);
        let p = Point::new;
        assert_eq!(parts.len(), 3, "fill, sides and folds");
        assert!(parts[0].fill == Fill::Cell && !parts[0].stroke);
        // The corners beside the bottom stay square, the top ones folded 10 deep.
        assert_eq!(
            parts[1].path,
            [
                PathCmd::MoveTo(p(0.0, 50.0)),
                PathCmd::LineTo(p(0.0, 10.0)),
                PathCmd::LineTo(p(10.0, 0.0)),
                PathCmd::LineTo(p(90.0, 0.0)),
                PathCmd::LineTo(p(100.0, 10.0)),
                PathCmd::LineTo(p(100.0, 50.0)),
            ]
        );
        assert_eq!(
            parts[2].path,
            [
                PathCmd::MoveTo(p(0.0, 10.0)),
                PathCmd::LineTo(p(10.0, 10.0)),
                PathCmd::LineTo(p(10.0, 0.0)),
                PathCmd::MoveTo(p(90.0, 0.0)),
                PathCmd::LineTo(p(90.0, 10.0)),
                PathCmd::LineTo(p(100.0, 10.0)),
            ]
        );
    }

    #[test]
    fn a_basic_rects_second_outline_runs_indent_inside_it_the_other_way_round() {
        let s = style(
            "shape=mxgraph.basic.rect;rectStyle=snip;indent=4;rectOutline=double;\
             fillColor2=#ff0000;",
            false,
        );
        let parts = vertex("mxgraph.basic.rect", R, &s);
        assert_eq!(parts.len(), 3, "fill, inside and lines");
        assert!(parts[0].fill == Fill::Cell && !parts[0].stroke);
        assert!(matches!(parts[1].fill, Fill::Own(_)) && !parts[1].stroke);
        assert!(parts[2].fill == Fill::None && parts[2].stroke);
        // Each corner snipped 10 deep outside and, `indent` in, from 12 along each side.
        let p = Point::new;
        let inner = [p(12.0, 46.0), p(88.0, 46.0), p(96.0, 38.0), p(96.0, 12.0)];
        let inner = [
            inner.as_slice(),
            &[p(88.0, 4.0), p(12.0, 4.0), p(4.0, 12.0), p(4.0, 38.0)],
        ];
        let mut ring = vec![PathCmd::MoveTo(p(4.0, 38.0))];
        ring.extend(inner.concat().into_iter().map(PathCmd::LineTo));
        ring.push(PathCmd::Close);
        assert!(parts[2].path.ends_with(&ring), "{:?}", parts[2].path);
        assert_eq!(
            parts[2].path.len(),
            10 + ring.len(),
            "the outer outline first"
        );
    }

    #[test]
    fn a_basic_rect_frame_is_the_band_between_its_outlines_by_each_run_of_sides() {
        let s = style(
            "shape=mxgraph.basic.rect;rectOutline=frame;bottom=0;",
            false,
        );
        let parts = vertex("mxgraph.basic.rect", R, &s);
        let p = Point::new;
        assert_eq!(parts.len(), 1);
        assert!(parts[0].fill == Fill::Cell && parts[0].stroke);
        let band = [
            p(0.0, 0.0),
            p(100.0, 0.0),
            p(100.0, 50.0),
            p(98.0, 50.0),
            p(98.0, 2.0),
        ];
        let mut path = vec![PathCmd::MoveTo(p(0.0, 50.0))];
        path.extend(
            band.into_iter()
                .chain([p(2.0, 2.0), p(2.0, 50.0)])
                .map(PathCmd::LineTo),
        );
        path.push(PathCmd::Close);
        assert_eq!(parts[0].path, path);
    }

    #[test]
    fn a_folders_tab_sits_right_or_left_and_its_label_below_it() {
        let tab = |s: &str| corners(&vertex("folder", R, &style(s, false))[0].path)[..4].to_vec();
        let p = Point::new;
        assert_eq!(
            tab("shape=folder;"),
            [p(40.0, 20.0), p(40.0, 0.0), p(100.0, 0.0), p(100.0, 20.0)]
        );
        assert_eq!(
            tab("shape=folder;tabPosition=left;tabWidth=30;tabHeight=10;"),
            [p(0.0, 10.0), p(0.0, 0.0), p(30.0, 0.0), p(30.0, 10.0)]
        );
        let s = style("shape=folder;boundedLbl=1;", false);
        assert_eq!(
            super::super::label_bounds("folder", R, &s, false),
            Rect::new(0.0, 15.0, 100.0, 35.0)
        );
    }

    #[test]
    fn a_waypoint_is_a_dot_in_the_stroke_colour() {
        let parts = vertex("waypoint", R, &style("shape=waypoint;size=6;", false));
        assert!(matches!(parts[0].fill, Fill::Own(_)));
        let dot = path_bounds(&parts[0].path).unwrap();
        // `size` less 2, and the stroke on either side.
        assert!(same_box(dot, Rect::new(47.0, 22.0, 6.0, 6.0)), "{dot:?}");
        assert_eq!(
            parts[1].fill,
            Fill::None,
            "an unpainted box that takes clicks"
        );
        let end = vertex("endState", R, &style("shape=endState;", false));
        assert_eq!(end.len(), 2, "a disc in a ring");
    }
}

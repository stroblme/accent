// Derived from draw.io shapes/mxAWS4.js (Apache-2.0, Copyright (c) 2006-2026 JGraph Holdings Ltd / draw.io AG), ported to Rust and modified for accent; see crates/drawio/NOTICE.
//! The shapes of draw.io's AWS palettes that draw a box and place a library stencil in it, the
//! icon their style names: the parts here are the box, and the scene draws the [`icon`] over it.

use super::{Fill, Part, rect};
use crate::geom::Rect;
use crate::style::{Color, Resolved};

/// A library stencil a shape places in its box, filled in `ink` and stroked with nothing.
#[derive(Debug, Clone, PartialEq)]
pub struct Icon<'a> {
    pub name: &'a str,
    pub rect: Rect,
    pub ink: Color,
}

/// `mxgraph.aws4.resourceIcon`: its box filled, unstroked (`mxShapeAws4ResourceIcon`).
pub(super) fn resource_icon(b: Rect) -> Vec<Part> {
    vec![Part::filled(rect(b), Fill::Cell)]
}

/// `mxgraph.aws4.productIcon`: its box in the line's colour, and inside it, 1 in from the top,
/// a square as wide as the box in the fill (`mxShapeAws4ProductIcon`).
pub(super) fn product_icon(b: Rect, style: &Resolved) -> Vec<Part> {
    let outer = style.color("strokeColor");
    let mut parts: Vec<Part> = (outer.into_iter())
        .map(|ink| Part::filled(rect(b), Fill::Own(ink)))
        .collect();
    let square = Rect::new(b.x + 1.0, b.y + 1.0, b.w - 2.0, b.w - 2.0);
    parts.push(Part::filled(rect(square), Fill::Cell));
    parts
}

/// `mxgraph.aws4.group` and `groupCenter`: its box, stroked unless `grStroke=0`
/// (`mxShapeAws4Group`, `mxShapeAws4GroupCenter`).
pub(super) fn group(b: Rect, style: &Resolved) -> Vec<Part> {
    match style.flag("grStroke", true) {
        true => vec![Part::body(rect(b))],
        false => vec![Part::filled(rect(b), Fill::Cell)],
    }
}

/// `mxgraph.aws4.group2`: its box, and a 25 square in the line's colour in its top-left corner
/// (`mxShapeAws4Group2`).
pub(super) fn group2(b: Rect, style: &Resolved) -> Vec<Part> {
    let mut parts = vec![Part::body(rect(b))];
    if let Some(ink) = style.color("strokeColor") {
        let square = Rect::new(b.x, b.y, 25.0, 25.0);
        parts.push(Part::filled(rect(square), Fill::Own(ink)));
    }
    parts
}

/// The icon `shape` places in `b`: `resIcon` over a resource icon's middle 80 %, `prIcon` over a
/// product icon's square less 15 % round it, and `grIcon` in a group's corner, or the middle of
/// its top, `grIconSize` square, each in the line's colour but a `group2`'s, white on its square.
/// `None` for any other shape, or a style that names no icon or no line.
// ponytail: a group's icon takes the fill's opacity, where draw.io gives it the line's
// (`strokeOpacity`).
pub fn icon<'a>(shape: &str, b: Rect, style: &'a Resolved) -> Option<Icon<'a>> {
    let size = style.num("grIconSize", 25.0);
    let line = style.color("strokeColor");
    let (key, rect, ink) = match shape {
        "mxgraph.aws4.resourceIcon" => {
            let inset = Rect::new(b.x + b.w * 0.1, b.y + b.h * 0.1, b.w * 0.8, b.h * 0.8);
            ("resIcon", inset, line)
        }
        // Measured on the width alone, as draw.io does.
        "mxgraph.aws4.productIcon" => {
            let (at, side) = (1.0 + b.w * 0.15, b.w * 0.7 - 2.0);
            ("prIcon", Rect::new(b.x + at, b.y + at, side, side), line)
        }
        "mxgraph.aws4.group" => ("grIcon", Rect::new(b.x, b.y, size, size), line),
        "mxgraph.aws4.groupCenter" => {
            let x = b.x + (b.w - size) * 0.5;
            ("grIcon", Rect::new(x, b.y, size, size), line)
        }
        "mxgraph.aws4.group2" => {
            let inset = Rect::new(b.x + size * 0.1, b.y + size * 0.1, size * 0.8, size * 0.8);
            ("grIcon", inset, Some(Color::WHITE))
        }
        _ => return None,
    };
    Some(Icon {
        name: style.get(key)?,
        rect,
        ink: ink?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shapes::tests::style;
    use crate::shapes::vertex;

    #[test]
    fn an_aws_icon_sits_where_its_shape_places_it_in_the_lines_colour() {
        let b = Rect::new(10.0, 20.0, 100.0, 120.0);
        let at = |s: &str| {
            let style = style(s, false);
            let shape = style.shape().to_string();
            icon(&shape, b, &style).map(|i| (i.name.to_string(), i.rect, i.ink))
        };
        let red = Color::rgb(255, 0, 0);
        assert_eq!(
            at("shape=mxgraph.aws4.resourceIcon;resIcon=mxgraph.aws4.lambda;strokeColor=#ff0000;"),
            Some((
                "mxgraph.aws4.lambda".into(),
                Rect::new(20.0, 32.0, 80.0, 96.0),
                red
            ))
        );
        assert_eq!(
            at("shape=mxgraph.aws4.productIcon;prIcon=mxgraph.aws4.s3;strokeColor=#ff0000;")
                .map(|i| i.1),
            Some(Rect::new(26.0, 36.0, 68.0, 68.0)),
            "on the width alone"
        );
        assert_eq!(
            at("shape=mxgraph.aws4.groupCenter;grIcon=mxgraph.aws4.vpc;grIconSize=30;")
                .map(|i| i.1),
            Some(Rect::new(45.0, 20.0, 30.0, 30.0))
        );
        assert_eq!(
            at("shape=mxgraph.aws4.group2;grIcon=mxgraph.aws4.vpc;").map(|i| i.2),
            Some(Color::WHITE)
        );
        assert_eq!(
            at("shape=mxgraph.aws4.resourceIcon;"),
            None,
            "no icon named"
        );
        assert_eq!(
            at("shape=mxgraph.aws4.group;grIcon=x;strokeColor=none;"),
            None
        );
        assert_eq!(at("shape=rect;resIcon=mxgraph.aws4.lambda;"), None);
    }

    #[test]
    fn an_aws_product_icons_square_is_as_wide_as_its_box_inside_the_lines_colour() {
        let b = Rect::new(0.0, 0.0, 80.0, 100.0);
        let s = style("shape=mxgraph.aws4.productIcon;strokeColor=#ffffff;", false);
        let parts = vertex("mxgraph.aws4.productIcon", b, &s);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0], Part::filled(rect(b), Fill::Own(Color::WHITE)));
        let square = Rect::new(1.0, 1.0, 78.0, 78.0);
        assert_eq!(parts[1], Part::filled(rect(square), Fill::Cell));
    }
}

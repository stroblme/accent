//! A sheet's lines as Pango layouts, one a paragraph, as GtkTextView lays its lines out: the tags
//! on each run merged into one look and that look into Pango attributes, the tags at a line's
//! start giving its paragraph's values. GTK's rules, read in GTK 4.22's `gtktextattributes.c`
//! (`_gtk_text_attributes_fill_from_tags`) and `gtktextlayout.c` (`set_para_values`,
//! `add_text_attrs`, `add_generic_attrs`, `add_paintable_attrs`):
//!
//! - The tags apply lowest priority first over the view's defaults, a later tag's value
//!   replacing an earlier one's for each property it sets. A margin replaces too (no tag here
//!   accumulates margins), so a tag's margin is measured from the text's edge, not added.
//! - A tag's font fields are merged over the font so far; its scales multiply, and the product
//!   goes in as a scale attribute over the merged font.
//! - Colours, underline, strikethrough, rise, letter spacing, line height and font features
//!   each go in as their attribute over the run; a colour's alpha as its alpha attribute.
//! - The paragraph's alignment, indent, margins, the room above and below, its wrap and its
//!   background come from the tags on its first character: GTK takes them from the first
//!   segment it lays out, toggles at the line's start included.
//! - The line break is left out of the text, but its tags still cover it, so an empty line is
//!   as tall as those tags' font makes it.
//! - A paintable is a shape as large as its intrinsic size standing on the baseline, lowered
//!   or raised with the rise its tags give it.

use crate::preview::{Draw, Para};
use gtk::prelude::*;
use gtk::{gdk, pango};
use std::collections::HashMap;

/// A paragraph laid out.
pub(super) struct Laid {
    pub para: Para,
    pub layout: pango::Layout,
    /// Where its text starts from the sheet's left edge, its left margin, and how wide it is.
    pub x: f64,
    pub width: f64,
    /// The room above and below it, in pixels.
    pub above: f64,
    pub below: f64,
    /// Each line's top, height and baseline in the layout, and its start from the layout's left.
    pub lines: Vec<Line>,
    /// Each object's place in the layout: its line, its left, its top, its size.
    pub places: Vec<(usize, f64, f64, f64, f64)>,
    /// What the paragraph's background is painted in, a conflict side's tint.
    pub background: Option<gdk::RGBA>,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Line {
    pub top: f64,
    pub height: f64,
    pub baseline: f64,
    pub x: f64,
}

/// What a run of text looks like under its tags, and the paragraph's values its first run gives.
#[derive(Clone)]
struct Look {
    font: pango::FontDescription,
    scale: f64,
    fg: Option<gdk::RGBA>,
    bg: Option<gdk::RGBA>,
    underline: pango::Underline,
    strikethrough: bool,
    rise: i32,
    letter_spacing: i32,
    line_height: f32,
    features: Option<String>,
    left: i32,
    right: i32,
    indent: i32,
    above: i32,
    below: i32,
    justification: gtk::Justification,
    wrap: gtk::WrapMode,
    background: Option<gdk::RGBA>,
}

impl Look {
    /// The view's defaults: the prose's font at `px`, the view's wrapping, and nothing else.
    fn base(context: &pango::Context, px: f64) -> Look {
        let mut font = context.font_description().unwrap_or_default();
        font.set_absolute_size(px * f64::from(pango::SCALE));
        Look {
            font,
            scale: 1.0,
            fg: None,
            bg: None,
            underline: pango::Underline::None,
            strikethrough: false,
            rise: 0,
            letter_spacing: 0,
            line_height: 0.0,
            features: None,
            left: 0,
            right: 0,
            indent: 0,
            above: 0,
            below: 0,
            justification: gtk::Justification::Left,
            wrap: gtk::WrapMode::WordChar,
            background: None,
        }
    }

    /// This look under `tags`, lowest priority first.
    fn merged(&self, tags: &[gtk::TextTag]) -> Look {
        let mut look = self.clone();
        for tag in tags {
            if let Some(font) = tag.font_desc() {
                look.font.merge(Some(&font), true);
            }
            if tag.is_scale_set() {
                look.scale *= tag.scale();
            }
            let colour = |set: bool, rgba: Option<gdk::RGBA>, was: Option<gdk::RGBA>| match set {
                true => rgba,
                false => was,
            };
            look.fg = colour(tag.is_foreground_set(), tag.foreground_rgba(), look.fg);
            look.bg = colour(tag.is_background_set(), tag.background_rgba(), look.bg);
            look.background = colour(
                tag.is_paragraph_background_set(),
                tag.paragraph_background_rgba(),
                look.background,
            );
            let set = |flag: bool, value: i32, was: i32| if flag { value } else { was };
            look.rise = set(tag.is_rise_set(), tag.rise(), look.rise);
            look.letter_spacing = set(
                tag.is_letter_spacing_set(),
                tag.letter_spacing(),
                look.letter_spacing,
            );
            look.left = set(tag.is_left_margin_set(), tag.left_margin(), look.left);
            look.right = set(tag.is_right_margin_set(), tag.right_margin(), look.right);
            look.indent = set(tag.is_indent_set(), tag.indent(), look.indent);
            look.above = set(
                tag.is_pixels_above_lines_set(),
                tag.pixels_above_lines(),
                look.above,
            );
            look.below = set(
                tag.is_pixels_below_lines_set(),
                tag.pixels_below_lines(),
                look.below,
            );
            if tag.is_underline_set() {
                look.underline = tag.underline();
            }
            if tag.is_strikethrough_set() {
                look.strikethrough = tag.is_strikethrough();
            }
            if tag.is_line_height_set() {
                look.line_height = tag.line_height();
            }
            if tag.is_font_features_set() {
                look.features = tag.font_features().map(|f| f.to_string());
            }
            if tag.is_justification_set() {
                look.justification = tag.justification();
            }
            if tag.wraps_mode_set() {
                look.wrap = tag.wrap_mode();
            }
        }
        look
    }

    /// Its attributes over `range` of the paragraph's bytes, into `attrs`.
    fn attributes(&self, range: std::ops::Range<usize>, attrs: &pango::AttrList) {
        let put = |mut attr: pango::Attribute| {
            attr.set_start_index(range.start as u32);
            attr.set_end_index(range.end as u32);
            attrs.insert(attr);
        };
        put(pango::AttrFontDesc::new(&self.font).into());
        if self.scale != 1.0 {
            put(pango::AttrFloat::new_scale(self.scale).into());
        }
        let channel = |c: f32| (c.clamp(0.0, 1.0) * 65535.0).round() as u16;
        if let Some(fg) = self.fg {
            let (r, g, b) = (channel(fg.red()), channel(fg.green()), channel(fg.blue()));
            put(pango::AttrColor::new_foreground(r, g, b).into());
            put(pango::AttrInt::new_foreground_alpha(channel(fg.alpha())).into());
        }
        if let Some(bg) = self.bg {
            let (r, g, b) = (channel(bg.red()), channel(bg.green()), channel(bg.blue()));
            put(pango::AttrColor::new_background(r, g, b).into());
            put(pango::AttrInt::new_background_alpha(channel(bg.alpha())).into());
        }
        if self.underline != pango::Underline::None {
            put(pango::AttrInt::new_underline(self.underline).into());
        }
        if self.strikethrough {
            put(pango::AttrInt::new_strikethrough(true).into());
        }
        if self.rise != 0 {
            put(pango::AttrInt::new_rise(self.rise).into());
        }
        if self.letter_spacing != 0 {
            put(pango::AttrInt::new_letter_spacing(self.letter_spacing).into());
        }
        if self.line_height != 0.0 {
            put(pango::AttrFloat::new_line_height(f64::from(self.line_height)).into());
        }
        if let Some(features) = &self.features {
            put(pango::AttrFontFeatures::new(features).into());
        }
    }
}

/// Each set of tags met, a run's or a paragraph's start, merged once: a note's runs share a few
/// hundred sets, and reading a tag's properties is a GObject call each.
pub(super) struct Looks {
    base: Look,
    merged: HashMap<Vec<gtk::TextTag>, Look>,
}

impl Looks {
    /// Over the view's defaults: the prose's font in `context` at `px`.
    pub(super) fn new(context: &pango::Context, px: f64) -> Looks {
        Looks {
            base: Look::base(context, px),
            merged: HashMap::new(),
        }
    }

    fn of(&mut self, tags: &[gtk::TextTag]) -> &Look {
        let base = &self.base;
        (self.merged)
            .entry(tags.to_vec())
            .or_insert_with(|| base.merged(tags))
    }
}

/// The properties a tag may set that [`Look::merged`] reads; a tag setting any other is drawn
/// otherwise on paper than on screen, which the paper drill's tag guard reports.
#[cfg(feature = "bench")]
pub(super) fn unread(tag: &gtk::TextTag) -> Vec<&'static str> {
    let set = [
        (
            "background-full-height",
            tag.is_background_full_height_set(),
        ),
        ("editable", tag.is_editable_set()),
        ("fallback", tag.is_fallback_set()),
        ("insert-hyphens", tag.is_insert_hyphens_set()),
        ("invisible", tag.is_invisible_set()),
        ("language", tag.is_language_set()),
        ("overline", tag.is_overline_set()),
        ("overline-rgba", tag.is_overline_rgba_set()),
        ("pixels-inside-wrap", tag.is_pixels_inside_wrap_set()),
        ("sentence", tag.is_sentence_set()),
        ("show-spaces", tag.shows_spaces_set()),
        ("strikethrough-rgba", tag.is_strikethrough_rgba_set()),
        ("tabs", tag.is_tabs_set()),
        ("text-transform", tag.is_text_transform_set()),
        ("underline-rgba", tag.is_underline_rgba_set()),
        ("word", tag.is_word_set()),
        ("allow-breaks", tag.allows_breaks_set()),
        ("accumulative-margin", tag.is_accumulative_margin()),
    ];
    set.into_iter()
        .filter(|(_, s)| *s)
        .map(|(n, _)| n)
        .collect()
}

/// A paragraph laid out `width` pixels wide in `context`, its runs in `looks`, each picture or
/// formula taller than `room` scaled to it.
pub(super) fn lay(
    para: Para,
    context: &pango::Context,
    looks: &mut Looks,
    width: i32,
    room: f64,
) -> Laid {
    let first = para
        .runs
        .first()
        .map_or(&[][..], |(_, tags)| tags.as_slice());
    let paragraph = looks.of(first).clone();
    let attrs = pango::AttrList::new();
    let mut sizes = Vec::with_capacity(para.objects.len());
    let mut rises = Vec::with_capacity(para.objects.len());
    let mut from = 0;
    for (end, tags) in &para.runs {
        let look = looks.of(tags);
        look.attributes(from..*end, &attrs);
        for object in para.objects.iter().filter(|o| (from..*end).contains(&o.at)) {
            let (w, h) = (f64::from(object.size.0), f64::from(object.size.1));
            let fit = match (&object.draw, h > room) {
                (Draw::Figure(_) | Draw::Paintable(_), true) => room / h,
                _ => 1.0,
            };
            let (w, h) = (w * fit, h * fit);
            let s = f64::from(pango::SCALE);
            let rect = pango::Rectangle::new(0, (-h * s) as i32, (w * s) as i32, (h * s) as i32);
            let mut shape: pango::Attribute = pango::AttrShape::new(&rect, &rect).into();
            shape.set_start_index(object.at as u32);
            shape.set_end_index((object.at + '\u{fffc}'.len_utf8()) as u32);
            attrs.insert(shape);
            sizes.push((w, h));
            rises.push(f64::from(look.rise) / s);
        }
        from = *end;
    }
    let layout = pango::Layout::new(context);
    layout.set_text(&para.text);
    layout.set_attributes(Some(&attrs));
    let (alignment, justify) = match paragraph.justification {
        gtk::Justification::Right => (pango::Alignment::Right, false),
        gtk::Justification::Center => (pango::Alignment::Center, false),
        gtk::Justification::Fill => (pango::Alignment::Left, true),
        _ => (pango::Alignment::Left, false),
    };
    layout.set_alignment(alignment);
    layout.set_justify(justify);
    layout.set_indent(paragraph.indent * pango::SCALE);
    let wrap = match paragraph.wrap {
        gtk::WrapMode::Char => Some(pango::WrapMode::Char),
        gtk::WrapMode::Word => Some(pango::WrapMode::Word),
        gtk::WrapMode::WordChar => Some(pango::WrapMode::WordChar),
        _ => None,
    };
    if let Some(wrap) = wrap {
        let text = (width - paragraph.left - paragraph.right).max(1);
        layout.set_width(text * pango::SCALE);
        layout.set_wrap(wrap);
    }
    let lines = lines_of(&layout);
    let places = (para.objects.iter().zip(sizes).zip(rises))
        .map(|((object, (w, h)), rise)| {
            let (line, x) = layout.index_to_line_x(object.at as i32, false);
            let s = f64::from(pango::SCALE);
            let baseline = lines.get(line.max(0) as usize).map_or(0.0, |l| l.baseline);
            let x = f64::from(x) / s;
            // `index_to_line_x` is from the line's start, which is where the line starts.
            let start = lines.get(line.max(0) as usize).map_or(0.0, |l| l.x);
            (line.max(0) as usize, start + x, baseline - rise - h, w, h)
        })
        .collect();
    Laid {
        x: f64::from(paragraph.left),
        width: f64::from((width - paragraph.left - paragraph.right).max(1)),
        above: f64::from(paragraph.above),
        below: f64::from(paragraph.below),
        background: paragraph.background,
        para,
        layout,
        lines,
        places,
    }
}

/// Each line of `layout`: its top, height and baseline, and where it starts, in pixels.
fn lines_of(layout: &pango::Layout) -> Vec<Line> {
    let s = f64::from(pango::SCALE);
    let mut iter = layout.iter();
    let mut lines = Vec::new();
    loop {
        let (_, logical) = iter.line_extents();
        let (top, bottom) = iter.line_yrange();
        lines.push(Line {
            top: f64::from(top) / s,
            height: f64::from(bottom - top) / s,
            baseline: f64::from(iter.baseline()) / s,
            x: f64::from(logical.x()) / s,
        });
        if !iter.next_line() {
            return lines;
        }
    }
}

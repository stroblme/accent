//! The preview's text view: a source view with no language, so the editor's margins, scheme and
//! release apply to it unchanged. Below the text it paints what a tag cannot: the wash behind a
//! code block, the bar beside a quote, a callout's box and a rule. Copy writes each picture,
//! formula and table back as the markdown it came from.

use super::text::{Href, PAD};
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk};
use sourceview5::prelude::*;
use std::cell::{Cell, RefCell};

glib::wrapper! {
    pub struct PreviewView(ObjectSubclass<imp::PreviewView>)
        @extends sourceview5::View, gtk::TextView, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Scrollable;
}

/// What the view paints under the lines tagged with one of its tags, and in which colours.
pub(crate) struct Decor {
    pub code: gtk::TextTag,
    pub quote: gtk::TextTag,
    pub callout: gtk::TextTag,
    pub rule: gtk::TextTag,
    /// A block's last line, the gap below it no part of a box.
    pub gap: gtk::TextTag,
    /// A code block's first and last lines, whose room above and below holds its box's padding.
    pub fence_top: gtk::TextTag,
    pub fence_bottom: gtk::TextTag,
    /// A callout's last line, whose room below holds its box's padding and then the gap.
    pub callout_end: gtk::TextTag,
    /// The code wash and the callout tint, the accent bar, the rule line.
    pub surface: gdk::RGBA,
    pub accent: gdk::RGBA,
    pub line: gdk::RGBA,
}

/// What Copy writes for the selection, `None` for GTK's own.
type Copy = Box<dyn Fn() -> Option<String>>;
/// Told the view's new width.
type Width = Box<dyn Fn(i32)>;
/// Follows a link.
type Follow = Box<dyn Fn(&Href)>;

/// The bar beside a quote or a callout, and the rounding of a code block's and a callout's box.
const BAR: f32 = 3.0;
const ROUND: f32 = 6.0;

/// A page's buffer: no undo, no bracket matching.
pub(super) fn buffer() -> sourceview5::Buffer {
    let buffer = sourceview5::Buffer::new(None);
    buffer.set_enable_undo(false);
    buffer.set_highlight_matching_brackets(false);
    buffer
}

impl PreviewView {
    pub(super) fn new() -> PreviewView {
        glib::Object::builder()
            .property("buffer", buffer())
            .property("editable", false)
            .property("cursor-visible", false)
            .property("wrap-mode", gtk::WrapMode::WordChar)
            .build()
    }

    pub(super) fn set_decor(&self, decor: Decor) {
        *self.imp().decor.borrow_mut() = Some(decor);
        self.queue_draw();
    }

    pub(super) fn decor(&self) -> std::cell::Ref<'_, Option<Decor>> {
        self.imp().decor.borrow()
    }

    /// What Copy writes for the selection in place of GTK's text, `None` for GTK's own.
    pub(super) fn on_copy(&self, copy: impl Fn() -> Option<String> + 'static) {
        *self.imp().copy.borrow_mut() = Some(Box::new(copy));
    }

    /// What follows a link in a table's cell, which is a label of its own.
    pub(super) fn on_follow(&self, follow: impl Fn(&Href) + 'static) {
        *self.imp().follow.borrow_mut() = Some(Box::new(follow));
    }

    pub(super) fn follow(&self, href: &Href) {
        if let Some(follow) = self.imp().follow.borrow().as_ref() {
            follow(href);
        }
    }

    /// Told the view's width on an idle after an allocation that changed it, when a table can
    /// be sized again without resizing inside a layout.
    pub(super) fn on_width(&self, width: impl Fn(i32) + 'static) {
        *self.imp().on_width.borrow_mut() = Some(Box::new(width));
    }

    /// Paint the decorations of the lines on screen: a block's run of lines under one tag is one
    /// box ([`boxes`]).
    fn decorate(&self, snapshot: &gtk::Snapshot) {
        let decor = self.imp().decor.borrow();
        let Some(decor) = decor.as_ref() else {
            return;
        };
        let visible = self.visible_rect();
        let (left, right) = (
            self.left_margin() as f32,
            (visible.width() - self.right_margin()) as f32,
        );
        let (mut line, _) = self.line_at_y(visible.y());
        line.set_line_offset(0);
        let mut lines = Vec::new();
        loop {
            let (y, height) = self.line_yrange(&line);
            lines.push(decor.line(&line, f64::from(y), f64::from(height)));
            if y > visible.y() + visible.height() || !line.forward_line() {
                break;
            }
        }
        for (kind, top, bottom) in boxes(lines, decor.room()) {
            let (top, height) = (top as f32, (bottom - top) as f32);
            match kind {
                Boxed::Code => {
                    let rect = graphene::Rect::new(left, top, right - left, height);
                    rounded(snapshot, &rect, [ROUND; 4], &decor.surface);
                }
                Boxed::Quote => {
                    let rect = graphene::Rect::new(left, top, BAR, height);
                    snapshot.append_color(&decor.accent, &rect);
                }
                Boxed::Callout => {
                    let rect = graphene::Rect::new(left, top, right - left, height);
                    rounded(snapshot, &rect, [0.0, ROUND, ROUND, 0.0], &decor.surface);
                    let bar = graphene::Rect::new(left, top, BAR, height);
                    snapshot.append_color(&decor.accent, &bar);
                }
                Boxed::Rule => {
                    let y = top + height / 2.0;
                    let rect = graphene::Rect::new(left, y.round(), right - left, 1.0);
                    snapshot.append_color(&decor.line, &rect);
                }
            }
        }
    }
}

/// The boxes the view paints under a block's lines.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Boxed {
    Code,
    Quote,
    Callout,
    Rule,
}

/// A line as its decoration reads it: the box it is in, where its room starts and how tall it
/// is, and which of the tags that bound a box it has.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Line {
    pub kind: Option<Boxed>,
    pub y: f64,
    pub height: f64,
    pub fence_top: bool,
    pub fence_bottom: bool,
    pub callout_end: bool,
    pub gap: bool,
}

/// The room the bounding tags hold: above a code block's first line, below its last, and below a
/// block's last line.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Room {
    pub fence_top: f64,
    pub fence_bottom: f64,
    pub gap: f64,
}

impl Decor {
    /// `at`'s line, at `y` and `height`, as [`boxes`] reads it.
    pub(crate) fn line(&self, at: &gtk::TextIter, y: f64, height: f64) -> Line {
        let kinds = [
            (&self.code, Boxed::Code),
            (&self.quote, Boxed::Quote),
            (&self.callout, Boxed::Callout),
            (&self.rule, Boxed::Rule),
        ];
        Line {
            kind: kinds
                .into_iter()
                .find(|(t, _)| at.has_tag(*t))
                .map(|(_, k)| k),
            y,
            height,
            fence_top: at.has_tag(&self.fence_top),
            fence_bottom: at.has_tag(&self.fence_bottom),
            callout_end: at.has_tag(&self.callout_end),
            gap: at.has_tag(&self.gap),
        }
    }

    pub(crate) fn room(&self) -> Room {
        Room {
            fence_top: f64::from(self.fence_top.pixels_above_lines()),
            fence_bottom: f64::from(self.fence_bottom.pixels_below_lines()),
            gap: f64::from(self.gap.pixels_below_lines()),
        }
    }
}

/// The boxes under `lines`, in order, each its kind, top and bottom: a block's run of lines in one
/// kind is one box. A code block's box holds PAD of its first and last lines' room, a callout's all
/// of its title's room above and its last line's but the gap below; other boxes end at their text,
/// the gap below their block outside them; a rule's line is all its own.
pub(crate) fn boxes(lines: impl IntoIterator<Item = Line>, room: Room) -> Vec<(Boxed, f64, f64)> {
    let pad = f64::from(PAD);
    let mut out = Vec::new();
    let mut run: Option<(Boxed, f64, f64)> = None;
    // Whether the run ended with its block: two code blocks a blank line apart are two boxes.
    let mut ended = false;
    for line in lines {
        let (y, height) = (line.y, line.height);
        let top = match line.fence_top {
            true => y + room.fence_top - pad,
            false => y,
        };
        let boxed = line.kind.is_some_and(|k| k != Boxed::Rule);
        let bottom = if line.fence_bottom {
            y + height - room.fence_bottom + pad
        } else if line.callout_end || (line.gap && boxed) {
            y + height - room.gap
        } else {
            y + height
        };
        run = match (run, line.kind) {
            (Some((k, start, _)), Some(now)) if k == now && !ended => Some((k, start, bottom)),
            (run, kind) => {
                out.extend(run);
                kind.map(|k| (k, top, bottom))
            }
        };
        ended = line.gap || line.fence_bottom || line.callout_end;
    }
    out.extend(run);
    out
}

/// `rect` filled in `colour` with corners rounded by `radii` (top left, top right, bottom right,
/// bottom left).
fn rounded(snapshot: &gtk::Snapshot, rect: &graphene::Rect, radii: [f32; 4], colour: &gdk::RGBA) {
    let corner = |r: f32| graphene::Size::new(r, r);
    let shape = gsk::RoundedRect::new(
        *rect,
        corner(radii[0]),
        corner(radii[1]),
        corner(radii[2]),
        corner(radii[3]),
    );
    snapshot.push_rounded_clip(&shape);
    snapshot.append_color(colour, rect);
    snapshot.pop();
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct PreviewView {
        pub(super) decor: RefCell<Option<Decor>>,
        pub copy: RefCell<Option<Copy>>,
        pub on_width: RefCell<Option<Width>>,
        pub(super) follow: RefCell<Option<Follow>>,
        pub width: Cell<i32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PreviewView {
        const NAME: &'static str = "AccentPreviewView";
        type Type = super::PreviewView;
        type ParentType = sourceview5::View;
    }

    impl ObjectImpl for PreviewView {}

    impl WidgetImpl for PreviewView {
        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);
            if self.width.replace(width) != width {
                let view = self.obj().downgrade();
                glib::idle_add_local_once(move || {
                    if let Some(view) = view.upgrade()
                        && let Some(told) = view.imp().on_width.borrow().as_ref()
                    {
                        told(view.imp().width.get());
                    }
                });
            }
        }
    }

    impl TextViewImpl for PreviewView {
        fn snapshot_layer(&self, layer: gtk::TextViewLayer, snapshot: gtk::Snapshot) {
            if layer == gtk::TextViewLayer::BelowText {
                self.obj().decorate(&snapshot);
            }
            self.parent_snapshot_layer(layer, snapshot);
        }

        fn copy_clipboard(&self) {
            let text = self.copy.borrow().as_ref().and_then(|copy| copy());
            match text {
                Some(text) => self.obj().clipboard().set_text(&text),
                None => self.parent_copy_clipboard(),
            }
        }
    }

    impl sourceview5::subclass::prelude::ViewImpl for PreviewView {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(kind: Option<Boxed>, y: f64) -> Line {
        Line {
            kind,
            y,
            height: 10.0,
            ..Line::default()
        }
    }

    /// A code block's run is one box holding PAD of its fences' room; a quote right under it in
    /// another block is a box of its own, its gap outside it; a rule is its line.
    #[test]
    fn a_run_of_lines_in_one_kind_is_one_box() {
        let room = Room {
            fence_top: 20.0,
            fence_bottom: 30.0,
            gap: 8.0,
        };
        let code = Some(Boxed::Code);
        let lines = [
            Line {
                fence_top: true,
                ..line(code, 0.0)
            },
            line(code, 10.0),
            Line {
                fence_bottom: true,
                ..line(code, 20.0)
            },
            line(Some(Boxed::Quote), 30.0),
            Line {
                gap: true,
                ..line(Some(Boxed::Quote), 40.0)
            },
            line(None, 50.0),
            line(Some(Boxed::Rule), 60.0),
            Line {
                fence_top: true,
                ..line(code, 70.0)
            },
        ];
        let pad = f64::from(PAD);
        assert_eq!(
            boxes(lines, room),
            vec![
                (Boxed::Code, 20.0 - pad, 30.0 - 30.0 + pad),
                (Boxed::Quote, 30.0, 42.0),
                (Boxed::Rule, 60.0, 70.0),
                (Boxed::Code, 70.0 + 20.0 - pad, 80.0),
            ]
        );
    }
}

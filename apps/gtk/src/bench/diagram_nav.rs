//! Reading through a diagram's pages with real input, through XTEST.

use super::diagram::{middle_on_screen, on_screen};
use super::*;

/// `count` empty pages of `height`: fitted, so each is at both its edges, or zoomed in to scroll
/// through.
fn blank_pages(count: usize, height: u32) -> String {
    let page = |i: usize| {
        format!(
            r#"<diagram name="P{i}" id="steady-{i}"><mxGraphModel pageWidth="400" pageHeight="{height}"><root><mxCell id="0"/><mxCell id="1" parent="0"/></root></mxGraphModel></diagram>"#
        )
    };
    let pages: String = (1..=count).map(page).collect();
    format!("<mxfile host=\"accent\">{pages}</mxfile>\n")
}

/// Labels over three pages, two of them matching `alpha` and one `^b`.
const LABELS: &str = r#"<mxfile host="accent">
  <diagram name="One" id="find-1"><mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/>
    <mxCell id="a" value="Alpha" style="rounded=0;" parent="1" vertex="1"><mxGeometry x="40" y="40" width="120" height="60" as="geometry"/></mxCell>
    <mxCell id="b" value="Beta" style="rounded=0;" parent="1" vertex="1"><mxGeometry x="240" y="40" width="120" height="60" as="geometry"/></mxCell>
  </root></mxGraphModel></diagram>
  <diagram name="Two" id="find-2"><mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/>
    <mxCell id="c" value="alpha two" style="rounded=0;" parent="1" vertex="1"><mxGeometry x="40" y="40" width="120" height="60" as="geometry"/></mxCell>
  </root></mxGraphModel></diagram>
  <diagram name="Three" id="find-3"><mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/>
    <mxCell id="d" value="Gamma" style="rounded=0;" parent="1" vertex="1"><mxGeometry x="40" y="40" width="120" height="60" as="geometry"/></mxCell>
    <mxCell id="e" value="Delta" style="rounded=0;fillColor=#333333;fontColor=#ffffff;" parent="1" vertex="1"><mxGeometry x="240" y="40" width="120" height="60" as="geometry"/></mxCell>
  </root></mxGraphModel></diagram>
</mxfile>
"#;

/// Two pages whose shapes link to each other, one to the web and one to the note `linked.md`
/// beside the diagram.
const LINKS: &str = r#"<mxfile host="accent">
  <diagram name="One" id="link-1"><mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/>
    <UserObject label="Go" link="data:page/id,link-2" id="go"><mxCell style="rounded=0;" parent="1" vertex="1"><mxGeometry x="40" y="40" width="120" height="60" as="geometry"/></mxCell></UserObject>
    <UserObject label="Web" link="https://example.org/" id="web"><mxCell style="rounded=0;" parent="1" vertex="1"><mxGeometry x="240" y="40" width="120" height="60" as="geometry"/></mxCell></UserObject>
    <UserObject label="Note" link="linked.md" id="note"><mxCell style="rounded=0;" parent="1" vertex="1"><mxGeometry x="440" y="40" width="120" height="60" as="geometry"/></mxCell></UserObject>
  </root></mxGraphModel></diagram>
  <diagram name="Two" id="link-2"><mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/>
    <UserObject label="Back" link="data:page/id,link-1" id="back"><mxCell style="rounded=0;" parent="1" vertex="1"><mxGeometry x="40" y="40" width="120" height="60" as="geometry"/></mxCell></UserObject>
  </root></mxGraphModel></diagram>
</mxfile>
"#;

/// The corners of the page [`corners`] writes, each a shape's id.
const CORNERS: [&str; 4] = ["top-left", "top-right", "bottom-left", "bottom-right"];

/// A page `w` by `h` without a sheet, with a shape in each of its [`CORNERS`], so fitted to a
/// canvas that size it has one near each corner of the pane. Each links to an address of its own,
/// long enough that a popover centred over the corner would cross the pane's side. A shape in
/// its middle links to a second page twenty times taller than wide, whose thumbnail at the
/// Outline strip's width is taller than any pane.
fn corners(w: i32, h: i32) -> String {
    let shapes: String = CORNERS
        .iter()
        .map(|id| {
            let x = if id.ends_with("left") { 0 } else { w - 200 };
            let y = if id.starts_with("top") { 0 } else { h - 100 };
            let link = address(id);
            format!(
                r#"<UserObject label="" link="{link}" id="{id}"><mxCell style="rounded=0;" parent="1" vertex="1"><mxGeometry x="{x}" y="{y}" width="200" height="100" as="geometry"/></mxCell></UserObject>"#
            )
        })
        .collect();
    let (mx, my) = (w / 2 - 100, h / 2 - 50);
    format!(
        r#"<mxfile host="accent"><diagram name="Corners" id="corners"><mxGraphModel page="0"><root><mxCell id="0"/><mxCell id="1" parent="0"/>{shapes}<UserObject label="" link="data:page/id,tall" id="middle"><mxCell style="rounded=0;" parent="1" vertex="1"><mxGeometry x="{mx}" y="{my}" width="200" height="100" as="geometry"/></mxCell></UserObject></root></mxGraphModel></diagram>
  <diagram name="Tall" id="tall"><mxGraphModel page="0"><root><mxCell id="0"/><mxCell id="1" parent="0"/><mxCell id="t" style="rounded=0;" parent="1" vertex="1"><mxGeometry x="0" y="0" width="100" height="2000" as="geometry"/></mxCell></root></mxGraphModel></diagram></mxfile>"#
    )
}

/// The address the shape in corner `id` of [`corners`] links to.
fn address(id: &str) -> String {
    format!("https://example.org/{id}/an-address-long-enough-to-cross-the-side-of-the-pane")
}

/// The link popover over `app`'s window that says `text`, once it is laid out where it goes,
/// however long a loaded machine takes: put up where it opens, it is placed again on the next
/// frame on its side and slid along (`link_popover`), so a frame has to pass after it first
/// shows, one asked for at each look until then. `what` names the wait in a timeout.
async fn popover_saying(app: &Rc<App>, what: &str, text: &str) -> Option<gtk::Popover> {
    let says = |w: &gtk::Widget| {
        w.downcast_ref::<gtk::Label>()
            .is_some_and(|l| l.label() == text)
    };
    let shown = std::cell::OnceCell::new();
    until("nav", what, 5_000, || {
        let popover = find_widget(app.window.upcast_ref(), &|w| {
            w.is::<gtk::Popover>() && w.is_visible() && find_widget(w, &says).is_some()
        })?;
        let frame = popover.frame_clock()?.frame_counter();
        let laid_out = popover.native()?.surface()?.width() > 1;
        if laid_out && frame >= *shown.get_or_init(|| frame) + 2 {
            return Some(popover);
        }
        popover.queue_draw();
        None
    })
    .await
    .and_downcast()
}

/// Where `popover`'s surface is in the pane it is parented to, and that pane.
fn placed(popover: &gtk::Popover) -> Option<(gdk::Rectangle, gtk::Widget)> {
    let pane = popover.parent()?;
    let root = pane.root()?;
    let (dx, dy) = root.surface_transform();
    let corner = pane.compute_point(&root, &graphene::Point::zero())?;
    let surface = popover.surface().and_downcast::<gdk::Popup>()?;
    let x = surface.position_x() - (f64::from(corner.x()) + dx) as i32;
    let y = surface.position_y() - (f64::from(corner.y()) + dy) as i32;
    let rect = gdk::Rectangle::new(x, y, surface.width(), surface.height());
    Some((rect, pane))
}

/// Whether `r`, in `pane`'s coordinates, is inside it.
fn inside(r: &gdk::Rectangle, pane: &gtk::Widget) -> bool {
    let (w, h) = (pane.width(), pane.height());
    r.x() >= 0 && r.y() >= 0 && r.x() + r.width() <= w && r.y() + r.height() <= h
}

/// `ACCENT_BENCH_DIAGRAM_NAV=spring:<rel>` writes five small pages to `<rel>` and turns them with
/// the wheel (DESIGN.md, Diagram): each step prints the page it left the reader on, the furthest
/// the page was pulled off its edge meanwhile and the pull once it has rested, presented last.
/// `find:<rel>` writes three pages of labels and searches them in the pane's find bar, then goes
/// to the last page through Go to Diagram Page…, printing the readout, the page and the selection.
/// `links:<rel>` writes two pages whose shapes link to each other and to the web, and with real
/// input shows a link with Ctrl held, selects a linked shape by Ctrl+click while editing, follows
/// a link by a click on its popover, shown again after the last one went, and one by a click on a
/// presented page, a plain click while editing selecting. Then, with the Outline pane up, it holds
/// Ctrl over a link near each corner of the pane and over one to a page taller than the pane,
/// printing where the pointer and the popover are in the pane, which side of the link it is on
/// and whether it is inside the pane, and the tall page's thumbnail's size. Last, a click on the
/// presented page follows the link to the note beside the diagram, which a note of the same name
/// at the root of the vault does not answer for, printing the note it opened.
pub(super) fn bench_diagram_nav(app: &Rc<App>, arg: &str) {
    match arg.split_once(':') {
        Some(("spring", rel)) => spring(app, rel),
        Some(("steady", rel)) => steady(app, rel),
        Some(("find", rel)) => find(app, rel),
        Some(("links", rel)) => links(app, rel),
        _ => {
            println!("bench nav unknown {arg}");
            bench_quit(app);
        }
    }
}

/// Write `text` to `rel`, open it, and hand over its tab once its page is laid out at the size
/// it keeps.
async fn opened(app: &Rc<App>, rel: &str, text: &str) -> Option<Rc<crate::diagram::DiagramTab>> {
    std::fs::write(app.root().join(rel), text).expect("write the diagram");
    // A file written a moment ago is only in the vault once the watcher has seen it.
    glib::timeout_future(Duration::from_millis(1500)).await;
    app.open_path(rel);
    until("nav", "laid out", files::WAIT, || {
        app.active_diagram().is_some_and(|tab| tab.laid_out())
    })
    .await;
    // A second tab slides the tab bar in, the canvas fitting the page again a little smaller on
    // each of its frames, so a pointer aimed before it is in can miss its shape.
    let bar = find_widget(app.pane().bar.upcast_ref(), &|w| w.is::<gtk::Revealer>());
    let bar = bar.and_downcast::<gtk::Revealer>();
    let settled = || {
        bar.as_ref()
            .is_none_or(|bar| bar.reveals_child() == bar.is_child_revealed())
    };
    until("nav", "the tab bar", 5_000, settled).await;
    let tab = app.active_diagram();
    if tab.is_none() {
        println!("bench nav no_tab");
    }
    tab
}

fn find(app: &Rc<App>, rel: &str) {
    let (app, rel) = (app.clone(), rel.to_string());
    glib::spawn_future_local(async move {
        let Some(tab) = opened(&app, &rel, LABELS).await else {
            return bench_quit(&app);
        };
        let pane = app.pane();
        let run = |action: &str| {
            let _ = WidgetExt::activate_action(&app.window, action, None);
        };
        let say = |step: &str| {
            println!(
                "bench nav find {step} readout={:?} page={} selected={:?}",
                pane.find.readout().0,
                tab.page_index() + 1,
                tab.selection()
            );
        };
        // Past the query box's own delay before it says what changed.
        let typed = |text: &str| pane.find.query_box().set_text(text);
        // Where a page's colour `rgb` shows under a match: the page's paper and ink taken to the
        // scheme's match background and foreground (`pdf::view::match_matrix`).
        let matched = |rgb: [u8; 3]| {
            let (background, foreground) = crate::editor::scheme_match_look()?;
            let page = accent_core::pdf::Theme::Recolour {
                paper: [255; 3],
                ink: [0; 3],
            };
            let (m, o) = crate::pdf::view::match_matrix(page, background, foreground);
            let channel = |i: usize| m[i * 5] * f32::from(rgb[i]) / 255.0 + o[i];
            Some([0, 1, 2].map(|i| (channel(i).clamp(0.0, 1.0) * 255.0).round() as u8))
        };
        // Whether the label of `cell` is painted as a matched word is in a note, `under` its text
        // shown as a match shows it somewhere on a grid over the text's box, about a sample a
        // pixel, as a label this small is mostly its glyphs' edges; and whether something there stands apart from that, as
        // its text does.
        let painted = |cell: &str, under: [u8; 3]| {
            let canvas = tab.key_target();
            let r = tab.label_rect(cell);
            let at: [_; 96] = std::array::from_fn(|i| {
                let r = r?;
                let (x, y) = ((i % 16) as f32 + 0.5, (i / 16) as f32 + 0.5);
                let p = gtk::graphene::Point::new(
                    r.x() + r.width() * x / 16.0,
                    r.y() + r.height() * y / 6.0,
                );
                canvas.compute_point(&app.window, &p)
            });
            // How far `px` is from the colour wanted, channel by channel.
            let gap = |px: Option<[u8; 3]>| {
                let (a, b) = px.zip(matched(under))?;
                Some([0, 1, 2].map(|i| u32::from(a[i].abs_diff(b[i]))))
            };
            let near = |px| gap(px).is_some_and(|d| d.iter().all(|d| *d <= 4));
            let apart = |px| gap(px).is_some_and(|d| d.iter().sum::<u32>() > 150);
            let pixels = super::pdf_words::pixels(&app, &format!("diagram-{cell}"), at);
            (pixels.into_iter().any(near), pixels.into_iter().any(apart))
        };
        run("win.find");
        typed("alpha");
        glib::timeout_future(Duration::from_millis(600)).await;
        say("alpha");
        println!(
            "bench nav find painted hit={} other={}",
            painted("a", [255; 3]).0,
            painted("b", [255; 3]).0
        );
        run("win.find-next");
        glib::timeout_future(Duration::from_millis(300)).await;
        say("next");
        run("win.find-next");
        glib::timeout_future(Duration::from_millis(300)).await;
        say("round");
        pane.find.toggles()[2].set_active(true);
        typed("^b");
        glib::timeout_future(Duration::from_millis(600)).await;
        say("regex");
        typed("(");
        glib::timeout_future(Duration::from_millis(600)).await;
        say("invalid");
        pane.find.close();
        run("win.diagram-go-to-page");
        glib::timeout_future(Duration::from_millis(300)).await;
        pane.find.line_box().set_text("3");
        pane.find.line_box().emit_activate();
        glib::timeout_future(Duration::from_millis(300)).await;
        say("go to page 3");
        // Put away, F3 and Shift+F3 step on from the hit shown.
        run("win.find");
        pane.find.toggles()[2].set_active(false);
        typed("alpha");
        glib::timeout_future(Duration::from_millis(600)).await;
        pane.find.close();
        run("win.find-next");
        glib::timeout_future(Duration::from_millis(300)).await;
        say("closed next");
        println!("bench nav find painted closed={}", painted("c", [255; 3]).0);
        run("win.find-previous");
        glib::timeout_future(Duration::from_millis(300)).await;
        say("closed previous");
        // A light label on a dark fill reads as well, its text in the match background.
        run("win.find");
        typed("delta");
        glib::timeout_future(Duration::from_millis(600)).await;
        let (dark, readable) = painted("e", [0x33; 3]);
        println!("bench nav find painted dark={dark} readable={readable}");
        bench_quit(&app);
    });
}

fn links(app: &Rc<App>, rel: &str) {
    let (app, rel) = (app.clone(), rel.to_string());
    // The note the diagram links to, beside it, and one of that name at the root.
    let beside = accent_core::path::resolve(accent_core::path::parent_dir(&rel), "linked.md");
    for note in [beside.as_str(), "linked.md"] {
        let path = app.root().join(note);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("make its folder");
        std::fs::write(path, format!("# {note}\n")).expect("write the note");
    }
    glib::spawn_future_local(async move {
        let Some(tab) = opened(&app, &rel, LINKS).await else {
            return bench_quit(&app);
        };
        // `up` pixels above the middle of cell `id` on the screen, as the page is laid out now.
        let above = |id: &str, up: f64| {
            let r = tab.frame_of(id).map(|r| tab.to_widget(&r))?;
            on_screen(
                &app,
                &tab.key_target(),
                r.x + r.w / 2.0,
                r.y + r.h / 2.0 - up,
            )
        };
        let at = |id: &str| above(id, 0.0).unwrap_or_default();
        let (go, web) = (at("go"), at("web"));
        super::git::xtest_now(&format!("move {go}; focus; keydown ctrl; move {web}")).await;
        let preview = popover_saying(&app, "the web link's preview", "https://example.org/")
            .await
            .and_then(|popover| find_widget(popover.upcast_ref(), &|w| w.is::<gtk::Label>()))
            .and_downcast::<gtk::Label>()
            .map(|label| label.label().to_string());
        println!("bench nav link preview={preview:?}");
        super::git::xtest(&format!("move {go}; down; up; keyup ctrl")).await;
        let say = |step: &str| {
            println!(
                "bench nav link {step} page={} selected={:?}",
                tab.page_index() + 1,
                tab.selection()
            );
        };
        say("ctrl-click");
        // Off the link without Ctrl until its popover goes, so the one Ctrl brings back below is
        // a fresh one, as a hand that wandered off and came back meets it.
        let off = above("go", -120.0).unwrap_or_default();
        super::git::xtest_now(&format!("move {off}")).await;
        let gone = || {
            find_widget(app.window.upcast_ref(), &|w| {
                w.is::<gtk::Popover>() && w.is_visible()
            })
            .is_none()
        };
        until("nav", "the page link's popover gone", 5_000, gone).await;
        // Ctrl over the shape and let go, then over to the middle of its popover, a surface of its
        // own: where its parent's puts it, its shadow and the content in it.
        let near = above("go", 1.0).unwrap_or_default();
        super::git::xtest_now(&format!("keydown ctrl; move {near}")).await;
        // Up, saying the page it leads to.
        let shown = popover_saying(&app, "the page link's popover", "Two").await;
        let over = shown.as_ref().and_then(|popover| {
            let content = popover.first_child()?;
            let bounds = content.compute_bounds(popover)?;
            let native = popover.native()?;
            let (sx, sy) = native.surface_transform();
            let surface = native.surface()?;
            let popup = surface.dynamic_cast_ref::<gdk::Popup>()?;
            Some(format!(
                "{} {}",
                f64::from(popup.position_x()) + sx + f64::from(bounds.center().x()),
                f64::from(popup.position_y()) + sy + f64::from(bounds.center().y())
            ))
        });
        let over = over.unwrap_or_default();
        // Ctrl let go and the pointer straight over to it, as a hand goes: a motion over the page
        // without Ctrl gives the popover its 400 ms (`LEAVE_MS`) for the pointer to reach it. The
        // click once the pointer is on its button.
        super::git::xtest_now(&format!("keyup ctrl; move {over}")).await;
        let button = (shown.as_ref())
            .and_then(|popover| find_widget(popover.upcast_ref(), &|w| w.is::<gtk::Button>()));
        let on = || {
            button
                .as_ref()
                .is_some_and(|b| b.state_flags().contains(gtk::StateFlags::PRELIGHT))
        };
        until("nav", "the pointer on the page link's popover", 5_000, on).await;
        super::git::xtest("down; up").await;
        say("popover");
        let back = at("back");
        super::git::xtest(&format!("move {back}; down; up")).await;
        say("click");
        app.set_presenting(true);
        glib::timeout_future(Duration::from_millis(500)).await;
        let back = at("back");
        super::git::xtest(&format!("move {back}; down; up")).await;
        say("presented click");
        app.set_presenting(false);
        // The Outline pane up from here, as its strip draws the thumbnail a page's link shows,
        // and the canvas measured once it has made room for it.
        app.show_pane("outline");
        glib::timeout_future(Duration::from_millis(1000)).await;
        let canvas = tab.key_target();
        let xml = corners(canvas.width(), canvas.height());
        let Some(fitted) = opened(&app, "corners.drawio", &xml).await else {
            return bench_quit(&app);
        };
        let canvas = fitted.key_target();
        for id in CORNERS {
            let Some(r) = fitted.frame_of(id).map(|r| fitted.to_widget(&r)) else {
                continue;
            };
            // Three pixels in from the shape's corner in the pane's corner.
            let (left, top) = (id.ends_with("left"), id.starts_with("top"));
            let x = if left { r.x + 3.0 } else { r.x + r.w - 3.0 };
            let y = if top { r.y + 3.0 } else { r.y + r.h - 3.0 };
            let at = on_screen(&app, &canvas, x, y).unwrap_or_default();
            super::git::xtest_now(&format!("keydown ctrl; move {at}")).await;
            let shown = popover_saying(&app, &format!("corner {id}"), &address(id)).await;
            let Some((shown, (r, pane))) = shown.and_then(|p| placed(&p).map(|at| (p, at))) else {
                println!("bench nav link corner {id} none");
                continue;
            };
            let pointer = canvas.compute_point(&pane, &graphene::Point::new(x as f32, y as f32));
            let pointer = pointer.map(|at| (at.x() as i32, at.y() as i32));
            let (pw, ph) = (pane.width(), pane.height());
            let (px, py, w, h) = (r.x(), r.y(), r.width(), r.height());
            println!(
                "bench nav link corner {id} pointer={pointer:?} popover=({px}, {py}, {w}, {h}) \
                 pane={pw}x{ph}"
            );
            println!(
                "bench nav link corner {id} side={:?} inside={}",
                shown.position(),
                inside(&r, &pane)
            );
        }
        super::git::xtest("keyup ctrl").await;
        // The middle shape's link to the tall page, with its thumbnail.
        let middle = fitted.frame_of("middle").map(|r| fitted.to_widget(&r));
        let at = middle.and_then(|r| on_screen(&app, &canvas, r.x + r.w / 2.0, r.y + r.h / 2.0));
        let at = at.unwrap_or_default();
        super::git::xtest_now(&format!("keydown ctrl; move {at}")).await;
        let shown = popover_saying(&app, "the tall page's popover", "Tall").await;
        match shown.and_then(|p| placed(&p).map(|at| (p, at))) {
            Some((shown, (r, pane))) => {
                let picture = find_widget(shown.upcast_ref(), &|w| w.is::<gtk::Picture>())
                    .and_downcast::<gtk::Picture>();
                let thumbnail = (picture.as_ref().and_then(|p| p.paintable()))
                    .map(|p| (p.intrinsic_width(), p.intrinsic_height()));
                let (side, size) = (shown.position(), (pane.width(), pane.height()));
                println!(
                    "bench nav link tall thumbnail={thumbnail:?} side={side:?} popover={r:?} \
                     pane={size:?}"
                );
                println!("bench nav link tall inside={}", inside(&r, &pane));
                // Where the thumbnail starts across the popover and its middle, against the
                // popover's middle.
                let bounds = picture.and_then(|p| p.compute_bounds(&shown));
                let across = bounds.map(|b| (b.x(), b.x() + b.width() / 2.0));
                let half = shown.width() as f32 / 2.0;
                println!("bench nav link tall thumbnail across={across:?} popover middle={half}");
                let centred = across.is_some_and(|(_, middle)| (middle - half).abs() <= 1.0);
                println!("bench nav link tall centred={centred}");
            }
            None => println!("bench nav link tall none"),
        }
        super::git::xtest("keyup ctrl").await;
        app.open_path(&rel);
        app.set_presenting(true);
        glib::timeout_future(Duration::from_millis(500)).await;
        let note = above("note", 0.0).unwrap_or_default();
        super::git::xtest(&format!("move {note}; down; up")).await;
        let key = || {
            app.active_doc()
                .map(|doc| doc.key())
                .filter(|key| key.ends_with(".md"))
        };
        let opened = until("nav", "the linked note", 5_000, key).await;
        println!("bench nav link file opened={opened:?}");
        app.set_presenting(false);
        bench_quit(&app);
    });
}

fn spring(app: &Rc<App>, rel: &str) {
    let (app, rel) = (app.clone(), rel.to_string());
    glib::spawn_future_local(async move {
        let Some(tab) = opened(&app, &rel, &blank_pages(5, 300)).await else {
            return bench_quit(&app);
        };
        // The furthest pull since the step began, sampled every 5 ms: a notch holds one 50 ms.
        let furthest = Rc::new(Cell::new(0.0_f64));
        let sampler = glib::timeout_add_local(
            Duration::from_millis(5),
            glib::clone!(
                #[weak]
                tab,
                #[strong]
                furthest,
                #[upgrade_or]
                glib::ControlFlow::Break,
                move || {
                    if tab.pull().abs() > furthest.get().abs() {
                        furthest.set(tab.pull());
                    }
                    glib::ControlFlow::Continue
                }
            ),
        );
        let at = middle_on_screen(&app, &tab.key_target()).unwrap_or_default();
        super::git::xtest(&format!("move {at}; focus")).await;
        let steps = [
            ("one notch", "scroll -1"),
            ("two notches", "scroll -2"),
            ("three notches", "scroll -3"),
            ("a spin of six", "scroll -6"),
            ("one notch up", "scroll 1"),
        ];
        for (name, scroll) in steps {
            furthest.set(0.0);
            super::git::xtest(scroll).await;
            // Past the spring back and the second a push is remembered, so each step starts afresh.
            glib::timeout_future(Duration::from_millis(1200)).await;
            println!(
                "bench nav spring {name} page={} pull={:.0} rested={:.0}",
                tab.page_index() + 1,
                furthest.get(),
                tab.pull()
            );
        }
        // A presented page is a slide: a notch turns it, and nothing is pulled.
        app.set_presenting(true);
        glib::timeout_future(Duration::from_millis(500)).await;
        furthest.set(0.0);
        super::git::xtest("scroll -1").await;
        println!(
            "bench nav spring presented one notch page={} pull={:.0}",
            tab.page_index() + 1,
            furthest.get()
        );
        app.set_presenting(false);
        sampler.remove();
        bench_quit(&app);
    });
}

/// `ACCENT_BENCH_DIAGRAM_NAV=steady:<rel>`: a steady wheel read through a diagram's pages while
/// edited, as a reader notches on page after page: fitted pages at 120 and 450 ms a notch,
/// presented ones, and pages taller than the view scrolled through and on, down and up, then paged
/// by Alt+wheel. Each run prints the pages it went through and the furthest pull after its last
/// turn, and on a `steady-times` line when each page was reached; an Alt run also the page it
/// ended on, its zoom and whether that page's top is at the top of the view.
fn steady(app: &Rc<App>, rel: &str) {
    let (app, rel) = (app.clone(), rel.to_string());
    glib::spawn_future_local(async move {
        let Some(tab) = opened(&app, &rel, &blank_pages(5, 300)).await else {
            return bench_quit(&app);
        };
        let at = middle_on_screen(&app, &tab.key_target()).unwrap_or_default();
        super::git::xtest(&format!("move {at}; focus")).await;
        let fitted = [
            ("fitted nine at 120 ms", notches(9, 120, true)),
            ("fitted nine at 450 ms", notches(9, 450, true)),
        ];
        for (name, steps) in fitted {
            tab.show_page(0);
            glib::timeout_future(Duration::from_millis(400)).await;
            read(&tab, name, &steps).await;
        }
        app.set_presenting(true);
        glib::timeout_future(Duration::from_millis(500)).await;
        tab.show_page(0);
        glib::timeout_future(Duration::from_millis(400)).await;
        read(&tab, "presented four at 120 ms", &notches(4, 120, true)).await;
        app.set_presenting(false);
        glib::timeout_future(Duration::from_millis(500)).await;

        let Some(tab) = opened(&app, &format!("tall-{rel}"), &blank_pages(4, 1200)).await else {
            return bench_quit(&app);
        };
        let at = middle_on_screen(&app, &tab.key_target()).unwrap_or_default();
        super::git::xtest(&format!("move {at}; focus")).await;
        tab.zoom_to(1.0);
        tab.scroll_by(0.0, -1e6);
        glib::timeout_future(Duration::from_millis(400)).await;
        read(
            &tab,
            "tall down twenty-eight at 120 ms",
            &notches(28, 120, true),
        )
        .await;
        tab.show_page(3);
        tab.zoom_to(1.0);
        tab.scroll_by(0.0, 1e6);
        glib::timeout_future(Duration::from_millis(400)).await;
        read(
            &tab,
            "tall up twenty-eight at 120 ms",
            &notches(28, 120, false),
        )
        .await;
        // Alt pages from part way down a page, a notch a page, onto each page's top at the zoom
        // it was at, going back up too, and with nothing pulled at an edge.
        tab.show_page(0);
        tab.zoom_to(1.0);
        tab.scroll_by(0.0, -1e6);
        glib::timeout_future(Duration::from_millis(400)).await;
        let top = page_top(&tab);
        tab.scroll_by(0.0, 300.0);
        glib::timeout_future(Duration::from_millis(400)).await;
        for (name, down) in [("down", true), ("up", false)] {
            let steps = format!("keydown alt; {}; keyup alt", notches(3, 120, down));
            read(&tab, &format!("tall alt {name} three at 120 ms"), &steps).await;
            println!(
                "bench nav steady alt {name} page={} zoom={:.2} on_top={}",
                tab.page_index() + 1,
                tab.scale(),
                (page_top(&tab) - top).abs() < 1.0
            );
        }
        bench_quit(&app);
    });
}

/// `count` wheel notches through XTEST, `gap_ms` apart, down or up.
fn notches(count: usize, gap_ms: u64, down: bool) -> String {
    // `scroll` waits 50 ms after its notch itself.
    let wait = gap_ms.saturating_sub(50) as f64 / 1000.0;
    let notch = format!("scroll {}; sleep {wait:.3}", if down { -1 } else { 1 });
    vec![notch; count].join("; ")
}

/// Send `steps` through XTEST, sampling every 5 ms the page the reader is on and the pull, and
/// print the pages gone through and the furthest pull after the last turn; on a second line when
/// each page was reached, in ms after the steps began, and where the page's top ended in the view.
async fn read(tab: &Rc<crate::diagram::DiagramTab>, name: &str, steps: &str) {
    let start = std::time::Instant::now();
    let pages = Rc::new(RefCell::new(vec![(tab.page_index() + 1, 0_u128)]));
    let pull = Rc::new(Cell::new(0.0_f64));
    let sampler = glib::timeout_add_local(
        Duration::from_millis(5),
        glib::clone!(
            #[weak]
            tab,
            #[strong]
            pages,
            #[strong]
            pull,
            #[upgrade_or]
            glib::ControlFlow::Break,
            move || {
                let page = tab.page_index() + 1;
                let mut pages = pages.borrow_mut();
                if pages.last().map(|p| p.0) != Some(page) {
                    pages.push((page, start.elapsed().as_millis()));
                    pull.set(0.0);
                }
                if tab.pull().abs() > pull.get().abs() {
                    pull.set(tab.pull());
                }
                glib::ControlFlow::Continue
            }
        ),
    );
    super::git::xtest(steps).await;
    // Past the rest and the spring back.
    glib::timeout_future(Duration::from_millis(600)).await;
    sampler.remove();
    let pages = pages.borrow();
    let path: Vec<String> = pages.iter().map(|(p, _)| p.to_string()).collect();
    let when: Vec<String> = pages[1..]
        .iter()
        .map(|(p, ms)| format!("{p}@{ms}"))
        .collect();
    let top = page_top(tab);
    println!(
        "bench nav steady {name} pages={} pull={:.0}",
        path.join(">"),
        pull.get()
    );
    println!(
        "bench nav steady-times {name} [{}] top={top:.0}",
        when.join(" ")
    );
}

/// Where the page's top is in the canvas.
fn page_top(tab: &crate::diagram::DiagramTab) -> f64 {
    tab.to_widget(&accent_drawio::Rect::new(0.0, 0.0, 1.0, 1.0))
        .y
}

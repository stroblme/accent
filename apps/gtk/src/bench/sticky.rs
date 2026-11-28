//! `ACCENT_BENCH_STICKY=1`: the caret's line kept out from under a note's sticky heading, through
//! XTEST keys, with GTK's scroll animations off and on. A key typed with the caret above the
//! view, the same with no heading up until the caret's line is at the top, Up onto the line
//! under the heading and Up held past the top of the view each end with the caret's line clear
//! of the heading (`clear=`), a held Up on every frame while animations are off (`hidden=`
//! counts the frames it was not). Page Up keeps the caret where it was on
//! screen, and an edit that was not typed leaves the view where it was. Writes `Sticky.md` into
//! the vault, a scratch one.

use super::*;

/// The note: two sections long enough that either heading can be scrolled off the top.
fn note() -> String {
    let section = |name: &str| {
        (1..=150)
            .map(|n| format!("{name} {n}\n"))
            .collect::<String>()
    };
    format!("# One\n\n{}\n# Two\n\n{}", section("one"), section("two"))
}

pub(super) fn bench_sticky(app: &Rc<App>) {
    let rel = "Sticky.md";
    if let Err(e) = std::fs::write(app.root().join(rel), note()) {
        println!("bench sticky not_written {e}");
        return bench_quit(app);
    }
    let app = app.clone();
    glib::spawn_future_local(async move {
        glib::timeout_future(Duration::from_millis(1000)).await;
        app.open_path(rel);
        let Some(tab) = until("sticky", "note tab", 20_000, || app.active()).await else {
            return bench_quit(&app);
        };
        glib::timeout_future(Duration::from_millis(1000)).await;
        if let Some(at) = super::diagram::middle_on_screen(&app, &tab.view) {
            super::git::xtest_now(&format!("move {at}; focus")).await;
        }
        tab.view.grab_focus();
        let settings = gtk::Settings::default().expect("settings");
        println!(
            "bench sticky animations={}",
            settings.is_gtk_enable_animations()
        );
        let scroller = tab.view.ancestor(gtk::ScrolledWindow::static_type());
        for animate in [false, true] {
            settings.set_gtk_enable_animations(animate);
            // A scrolled window reads the setting as it is mapped, so it is mapped again.
            if let Some(scroller) = &scroller {
                scroller.set_visible(false);
                scroller.set_visible(true);
            }
            glib::timeout_future(Duration::from_millis(300)).await;
            tab.view.grab_focus();
            typed(&tab, animate).await;
            unpinned(&tab, animate).await;
            up(&tab, animate).await;
            held(&tab, animate).await;
        }
        page(&tab).await;
        edit(&tab).await;
        bench_quit(&app);
    });
}

/// `x` typed with the caret on a line of the first section and the view down in the second.
async fn typed(tab: &Rc<Tab>, animate: bool) {
    caret_at(tab, 80);
    top_at(tab, 250).await;
    let count = tab.buffer.char_count();
    super::git::xtest_now("type x").await;
    until("sticky", "typed", 5000, || tab.buffer.char_count() != count).await;
    rest(tab).await;
    println!("bench sticky typed animate={animate} {}", against(tab));
}

/// `x` typed with the caret in the first section while the second's heading is the view's top
/// line, so no heading is up until the caret's line is at the top.
async fn unpinned(tab: &Rc<Tab>, animate: bool) {
    caret_at(tab, 80);
    top_at(tab, 153).await;
    let before = tab.caret_by_title().is_some();
    let count = tab.buffer.char_count();
    super::git::xtest_now("type x").await;
    until("sticky", "unpinned", 5000, || {
        tab.buffer.char_count() != count
    })
    .await;
    rest(tab).await;
    println!(
        "bench sticky unpinned animate={animate} before={before} {}",
        against(tab)
    );
}

/// Up from the second line of the view onto the first, which the heading lies over.
async fn up(tab: &Rc<Tab>, animate: bool) {
    top_at(tab, 100).await;
    caret_at(tab, 101);
    super::git::xtest_now("key Up").await;
    until("sticky", "up", 5000, || caret_line(tab) != 101).await;
    rest(tab).await;
    println!("bench sticky up animate={animate} {}", against(tab));
}

/// Up pressed a dozen times in a row from the second line of the view, as a held key repeats,
/// each frame meanwhile read for the caret's line under the heading (`hidden=`), and above the
/// view altogether (`above=`), where a scroll still on its way to the caret leaves it.
async fn held(tab: &Rc<Tab>, animate: bool) {
    let line = 101;
    top_at(tab, 100).await;
    caret_at(tab, line);
    let (hidden, above) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
    let tick = tab.view.add_tick_callback({
        let (tab, hidden, above) = (tab.clone(), hidden.clone(), above.clone());
        move |_, _| {
            if tab.caret_by_title().is_some_and(|(_, top, end)| top < end) {
                hidden.set(hidden.get() + 1);
            }
            if screen_y(&tab) < 0 {
                above.set(above.get() + 1);
            }
            glib::ControlFlow::Continue
        }
    });
    super::git::xtest_now(&["key Up"; 12].join("; ")).await;
    until("sticky", "held", 5000, || caret_line(tab) == line - 12).await;
    rest(tab).await;
    tick.remove();
    println!(
        "bench sticky held animate={animate} hidden={} above={} {}",
        hidden.get(),
        above.get(),
        against(tab)
    );
}

/// Page Up with the caret in the middle of the view: the view goes up a page and the caret stays
/// where it was on screen.
async fn page(tab: &Rc<Tab>) {
    top_at(tab, 250).await;
    let visible = tab.view.visible_rect();
    let (middle, _) = tab.view.line_at_y(visible.y() + visible.height() / 2);
    tab.buffer.place_cursor(&middle);
    let (before, value) = (screen_y(tab), scrolled(tab));
    let line = tab.view.iter_location(&middle).height();
    super::git::xtest_now("key Page_Up").await;
    until("sticky", "page", 5000, || caret_line(tab) != middle.line()).await;
    rest(tab).await;
    // GTK goes up a share of the view, not whole lines, so the caret's line lands within a line.
    let after = screen_y(tab);
    println!(
        "bench sticky page moved={} kept={} caret={before}>{after}",
        scrolled(tab) < value,
        (after - before).abs() < line
    );
}

/// Text put in at a caret above the view other than by a key: the view stays where it is.
async fn edit(tab: &Rc<Tab>) {
    caret_at(tab, 20);
    top_at(tab, 250).await;
    let value = scrolled(tab);
    let mut at = tab.buffer.iter_at_mark(&tab.buffer.get_insert());
    tab.buffer.insert(&mut at, "y");
    rest(tab).await;
    println!("bench sticky edit scrolled={}", scrolled(tab) != value);
}

fn caret_at(tab: &Tab, line: i32) {
    if let Some(at) = tab.buffer.iter_at_line(line) {
        tab.buffer.place_cursor(&at);
    }
}

fn caret_line(tab: &Tab) -> i32 {
    tab.buffer.iter_at_mark(&tab.buffer.get_insert()).line()
}

fn scrolled(tab: &Tab) -> f64 {
    tab.view.vadjustment().map_or(0.0, |a| a.value())
}

/// Where the caret's line starts in the view's pixels.
fn screen_y(tab: &Tab) -> i32 {
    let caret = (tab.view).iter_location(&tab.buffer.iter_at_mark(&tab.buffer.get_insert()));
    (tab.view)
        .buffer_to_window_coords(gtk::TextWindowType::Widget, 0, caret.y())
        .1
}

/// The view put at once with `line` at its top, then left to settle.
async fn top_at(tab: &Tab, line: i32) {
    if let (Some(at), Some(scroll)) = (tab.buffer.iter_at_line(line), tab.view.vadjustment()) {
        let (y, _) = tab.view.line_yrange(&at);
        scroll.set_value(scroll.value() - f64::from(tab.view.visible_rect().y() - y));
    }
    rest(tab).await;
}

/// Until the view has not scrolled for eight frames running, or two seconds.
async fn rest(tab: &Tab) {
    let (mut last, mut still) = (f64::NAN, 0);
    for _ in 0..120 {
        glib::timeout_future(Duration::from_millis(16)).await;
        let now = scrolled(tab);
        still = if now == last { still + 1 } else { 0 };
        last = now;
        if still == 8 {
            break;
        }
    }
}

/// Whether the caret's line starts clear of the heading up over the view, the heading, where the
/// caret's line starts and where the heading ends, and the caret's line and the view's top line.
fn against(tab: &Tab) -> String {
    let top = tab.view.line_at_y(tab.view.visible_rect().y()).0.line();
    let lines = format!("line={} top_line={top}", caret_line(tab));
    match tab.caret_by_title() {
        Some((title, top, end)) => {
            format!(
                "clear={} title={title:?} caret={top} end={end} {lines}",
                top >= end
            )
        }
        None => format!("clear=true title=none {lines}"),
    }
}

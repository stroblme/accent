//! The Graph tab (DESIGN.md, Graph): the whole vault, or with Show Whole Vault unchecked the file
//! in front and the files it links to or is linked from, on a canvas of our own ([`view`]), a
//! click opening a file beside the graph.
//!
//! The vault answers which files and links to show (`Vault::graph_all`, `Vault::graph_around`) on
//! a worker, and the tab diffs each answer against what it shows ([`model`]), so a node that stays
//! keeps its place and the force layout ([`worker`]) only makes room for what is new. A click grows
//! a local graph by the file clicked: it is one of the roots the vault is asked around from then
//! on. The find bar's query hides every node it does not answer ([`find`]).
//! One graph a window, keyed [`KEY`]: like a preview tab it is no file.

mod camera;
mod find;
mod model;
mod raster;
mod view;
mod window;
mod worker;

use super::*;
use accent_core::config::GraphView as Saved;
use accent_core::graph::layout::Spread;
use accent_core::graph::{NodeKind, Part, Shown};
use view::GraphView;

/// The graph tab's key, which names no file: what the session keeps it by.
pub(crate) const KEY: &str = "graph:";

/// The tab's icon, and its empty page's: tabler's `chart-dots-3`, the theme having no graph.
const ICON: &str = "links-graph-symbolic";

/// The empty page's name in the tab's holder.
const EMPTY: &str = "empty";

/// How long after the last change in the vault the graph asks again (DESIGN.md, Motion): a burst
/// of saves, a sync or a folder moved, costs one question.
const REFRESH: Duration = Duration::from_millis(300);

/// How long the vault's answer runs before a graph started afresh gives way to the loading page.
/// It is longer than a file's open (`loading::OPENING`, 160 ms), since the whole vault's answer,
/// which Show Graph opens on, lands 158–219 ms after the command on AMCOMP's generated vault
/// (2026-11-25, `ACCENT_BENCH_GRAPH=time`'s `query_ms`, 22 answers), and the spinner faded in for
/// a frame or two before the graph replaced it.
const GRACE: Duration = Duration::from_millis(300);

/// The spread slider's ends, from half d3's spacing to three times it, and the step it moves in,
/// which keeps each value exact, the default's 1 among them.
const SPREAD: (f64, f64, f64) = (0.5, 3.0, 0.25);

pub(crate) fn is_key(key: &str) -> bool {
    key == KEY
}

/// The graph's menu: Show Whole Vault; what is shown, Show Orphans while the whole vault is,
/// its action being off otherwise, and Show Arrows; Reset Graph. A toggle is drawn as a check, its
/// action carrying its state.
fn graph_menu() -> gio::Menu {
    let section = |actions: &[&str]| {
        let section = gio::Menu::new();
        for action in actions {
            let item = gio::MenuItem::new(Some(crate::actions::label_of(action)), Some(action));
            if *action == "win.graph-orphans" {
                item.set_attribute_value("hidden-when", Some(&"action-disabled".to_variant()));
            }
            section.append_item(&item);
        }
        section
    };
    let menu = gio::Menu::new();
    menu.append_section(None, &section(&["win.graph-all"]));
    menu.append_section(
        None,
        &section(&[
            "win.graph-unresolved",
            "win.graph-tags",
            "win.graph-images",
            "win.graph-orphans",
            "win.graph-arrows",
        ]),
    );
    menu.append_section(None, &section(&["win.graph-reset"]));
    menu
}

/// The graph's `menu` at `at` over `host`, as `widgets::popup_menu` shows it, with the keyboard
/// left on the graph once it closes. The press that opened it made the graph's pane the active
/// one, while the keyboard `popup_menu` gives back may be in another pane, which would then be
/// the active one again; the canvas takes it instead, the button keeping it after a keyboard's
/// open.
fn popup(
    host: &gtk::Box,
    menu: &gio::Menu,
    at: gdk::Rectangle,
    view: &GraphView,
) -> gtk::PopoverMenu {
    let popover = widgets::popup_menu(host, menu, Some(at));
    // After `popup_menu`'s own handler, which has given the keyboard back.
    popover.connect_closed(glib::clone!(
        #[weak]
        host,
        #[weak]
        view,
        move |_| {
            let focus = host.root().and_then(|root| root.focus());
            if !focus.is_some_and(|focus| focus.is_ancestor(&host)) {
                view.grab_focus();
            }
        }
    ));
    popover
}

/// The menu's button over the canvas's top right corner, a disc as opaque as the ring's buttons
/// over a page (DESIGN.md, PDF). Its menu holds Spread above Reset Graph, `spread` being the
/// slider's value, and hangs from `host` as the right-click's does, pointing at the button: once
/// closed, a popover of the button's own left the keyboard on the button rather than where it
/// was.
fn menu_button(spread: &gtk::Adjustment, host: &gtk::Box, view: &GraphView) -> gtk::Button {
    let button = gtk::Button::builder()
        .icon_name("view-more-symbolic")
        .tooltip_text("Graph Menu")
        .focus_on_click(false)
        .halign(gtk::Align::End)
        .valign(gtk::Align::Start)
        .margin_top(12)
        .margin_end(12)
        .build();
    // Added, so the class the icon gave the button stays.
    for class in ["circular", "opaque", "accent-floating"] {
        button.add_css_class(class);
    }
    button.update_property(&[
        gtk::accessible::Property::Label("Graph Menu"),
        gtk::accessible::Property::HasPopup(true),
    ]);
    let spread = spread.clone();
    button.connect_clicked(glib::clone!(
        #[weak]
        host,
        #[weak]
        view,
        move |button| {
            let Some(at) = button.compute_bounds(&host) else {
                return;
            };
            let menu = graph_menu();
            let item = gio::MenuItem::new(None, None);
            item.set_attribute_value("custom", Some(&"spread".to_variant()));
            let slider = gio::Menu::new();
            slider.append_item(&item);
            menu.insert_section(2, None, &slider);
            let at = gdk::Rectangle::new(
                at.x() as i32,
                at.y() as i32,
                at.width() as i32,
                at.height() as i32,
            );
            popup(&host, &menu, at, &view).add_child(&spread_row(&spread), "spread");
        }
    ));
    button
}

/// Spread's row in the menu: its name in line with the items' labels, past where their checks
/// go (Adwaita's 12 px padding and 22 px check), and the slider, the default marked.
fn spread_row(spread: &gtk::Adjustment) -> gtk::Box {
    let scale = gtk::Scale::builder()
        .adjustment(spread)
        .width_request(128)
        .hexpand(true)
        .build();
    scale.add_mark(Spread::default().0.into(), gtk::PositionType::Bottom, None);
    // A drag stops on the steps the keyboard takes, so it can land on the default again.
    scale.connect_change_value(|scale, _, value| {
        let step = SPREAD.2;
        scale.set_value((value / step).round() * step);
        glib::Propagation::Stop
    });
    scale.update_property(&[gtk::accessible::Property::Label("Spread")]);
    let row = gtk::Box::builder()
        .spacing(12)
        .margin_start(34)
        .margin_end(12)
        .build();
    row.append(&gtk::Label::new(Some("Spread")));
    row.append(&scale);
    row
}

/// What a question to the vault is for, which says how its answer is shown.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Ask {
    /// A part of the vault shown afresh, laid out cold: the first answer, Reset Graph, the whole
    /// vault turned on or off, and the graph started again around another file.
    Fresh,
    /// The roots grown by this key: what is new slides out of its node.
    Grow(String),
    /// The same roots asked again, the vault changed or something more or less shown: every
    /// node stays where it is.
    Again,
}

impl Ask {
    /// One question for two, the older's answer not shown: starting afresh wins over a grow, and
    /// a grow over asking again.
    fn and(self, newer: Ask) -> Ask {
        match (self, newer) {
            (Ask::Fresh, _) | (_, Ask::Fresh) => Ask::Fresh,
            (_, Ask::Grow(key)) => Ask::Grow(key),
            (older, Ask::Again) => older,
        }
    }
}

/// The tab's questions to the vault, one on its way at a time: whatever is asked meanwhile waits
/// for it as one question, the newest, and the answer on its way is then not shown. So toggles
/// pressed in a row or saves in a burst leave no backlog on the vault's workers, which go on with
/// a question once it is asked.
#[derive(Default)]
struct Asking {
    /// What the question on its way is for.
    running: Option<Ask>,
    /// The question asked since, for all those it stands for.
    waiting: Option<Ask>,
    /// The vault changed while the graph was hidden: it asks again once it is shown.
    stale: bool,
}

impl Asking {
    /// `ask` asked: what to ask the vault now, or nothing while a question is on its way.
    fn ask(&mut self, ask: Ask) -> Option<Ask> {
        self.stale = false;
        if self.running.is_some() {
            self.waiting = Some(match self.waiting.take() {
                Some(waiting) => waiting.and(ask),
                None => ask,
            });
            return None;
        }
        self.running = Some(ask.clone());
        Some(ask)
    }

    /// The question on its way answered: nothing to show its answer, else what to ask instead,
    /// for what both were for.
    fn answered(&mut self) -> Option<Ask> {
        let (running, waiting) = (self.running.take(), self.waiting.take());
        self.running = match (running, waiting) {
            (Some(running), Some(waiting)) => Some(running.and(waiting)),
            (_, waiting) => waiting,
        };
        self.running.clone()
    }
}

pub struct GraphTab {
    pub page: adw::TabPage,
    /// The page's child: blank, then loading, then the canvas, the empty page or a failure.
    holder: gtk::Stack,
    view: GraphView,
    /// The whole vault rather than the roots and their neighbours.
    all: Cell<bool>,
    shown: Cell<Shown>,
    /// The spread slider's value, which the canvas lays the nodes out at.
    spread: gtk::Adjustment,
    /// The question on its way to the vault and the one waiting for it.
    asking: RefCell<Asking>,
    /// Counts the questions asked, so only the last one's answer lands.
    asked: Cell<u64>,
    /// Whether it has been seeded, which waits until it is first on screen, and until then the
    /// files a restored graph was around.
    started: Cell<bool>,
    kept: RefCell<Vec<String>>,
    /// The question asked again after the vault changed ([`REFRESH`]).
    refresh: widgets::Debounce,
    /// The find bar's query and the nodes it found ([`find`]), and a count of the questions it
    /// asked, so only the newest answer lands.
    finding: RefCell<find::Find>,
    found: Cell<u64>,
    /// The last of those questions answered, for the drill.
    #[cfg(feature = "bench")]
    find_answered: Cell<u64>,
    /// The last question whose answer landed.
    answered: Cell<u64>,
    /// How long the answers took to land on the main loop, the diff and its apply, for the
    /// drill.
    #[cfg(feature = "bench")]
    landing_ms: Cell<f64>,
    /// When the first answer since the landings were last taken landed, for the drill.
    #[cfg(feature = "bench")]
    landed_at: Cell<Option<std::time::Instant>>,
    /// How much of `landing_ms` was the diff, for the drill.
    #[cfg(feature = "bench")]
    diff_ms: Cell<f64>,
    /// How many questions went to the vault, for the drill.
    #[cfg(feature = "bench")]
    questions: Cell<usize>,
}

impl GraphTab {
    /// What takes the keyboard: the canvas, or the page standing in for it.
    pub fn key_target(&self) -> gtk::Widget {
        match loading::shown(&self.holder) {
            true => self.view.clone().upcast(),
            false => (self.holder.visible_child()).unwrap_or_else(|| self.holder.clone().upcast()),
        }
    }

    /// Whether the graph shows `key`'s node.
    pub fn holds(&self, key: &str) -> bool {
        self.view.graph().index_of(key).is_some()
    }

    pub fn zoom_step(&self, out: bool) {
        self.view.zoom_step(out);
    }

    pub fn fit(&self) {
        self.view.fit();
    }

    pub fn zoom_label(&self) -> String {
        self.view.zoom_label()
    }

    /// The status bar's "42 files · 57 links".
    pub fn facts(&self) -> String {
        self.view.graph().facts()
    }

    /// What the session keeps of it: what its menu shows, its spread and its roots.
    pub fn saved(&self) -> Saved {
        Saved {
            all: self.all.get(),
            shown: self.shown.get(),
            spread: Spread(self.spread.value() as f32),
            arrows: self.view.arrows(),
            roots: match self.started.get() {
                true => self.view.graph().roots.clone(),
                false => self.kept.borrow().clone(),
            },
        }
    }

    /// Whether it shows the whole vault, under which Show Orphans applies.
    pub fn all(&self) -> bool {
        self.all.get()
    }

    /// Show the empty page: no file to start from, and not the whole vault.
    fn show_empty(&self) {
        let none = self.view.graph().changes(&Part::default(), None);
        self.view.apply(&none, None);
        self.holder.set_visible_child_name(EMPTY);
    }

    /// Say what the graph is around: the tab's tooltip, and what a screen reader hears.
    fn describe(&self) {
        let tooltip = match (self.all.get(), self.view.graph().roots.first()) {
            (true, _) => "Every link in the vault".to_string(),
            (false, Some(root)) => format!("Links around {}", doc::file_name(root)),
            (false, None) => "Graph".to_string(),
        };
        self.page.set_tooltip(&tooltip);
        let facts = self.facts().replace(" · ", ", ");
        self.view
            .update_property(&[gtk::accessible::Property::Description(&facts)]);
    }
}

#[cfg(feature = "bench")]
impl GraphTab {
    /// The nodes' keys, sorted, a ghost's ending in `?`.
    pub fn nodes(&self) -> Vec<String> {
        let mut keys: Vec<String> = (self.view.graph().nodes.iter())
            .map(|n| match n.kind {
                accent_core::graph::NodeKind::Missing => format!("{}?", n.key),
                _ => n.key.clone(),
            })
            .collect();
        keys.sort();
        keys
    }

    pub fn links(&self) -> usize {
        self.view.graph().edges.len()
    }

    pub fn roots(&self) -> Vec<String> {
        self.view.graph().roots.clone()
    }

    pub fn index_of(&self, key: &str) -> Option<usize> {
        self.view.graph().index_of(key)
    }

    /// The file drawn in the accent.
    pub fn front(&self) -> Option<String> {
        self.view.front()
    }

    /// The node the keyboard is on.
    pub fn current(&self) -> Option<String> {
        self.view.current()
    }

    /// A key pressed over the canvas.
    pub fn press_key(&self, key: gdk::Key) {
        self.view.press_key(key);
    }

    /// A press on `key`'s node, as a click lands one.
    pub fn press(&self, key: &str, keep: bool) {
        let at = self.view.graph().index_of(key);
        if let Some(i) = at {
            self.view.press(i, keep);
        }
    }

    /// The node lit, by key.
    pub fn lit(&self) -> Option<String> {
        self.view.lit()
    }

    /// Pan so `key`'s node sits at canvas point `at`.
    pub fn put(&self, key: &str, at: [f64; 2]) {
        self.view.put(key, at);
    }

    /// Whether the canvas is easing over to a place.
    pub fn easing(&self) -> bool {
        self.view.easing()
    }

    /// The keys of the nodes shown, sorted.
    pub fn shown(&self) -> Vec<String> {
        self.view.shown_keys()
    }

    /// Whether the find bar's last question to the vault was answered.
    pub fn find_landed(&self) -> bool {
        self.find_answered.get() == self.found.get()
    }

    /// Put the keyboard on `key`'s node, brought to the middle.
    pub fn put_keyboard(&self, key: &str) {
        self.view.set_current(key, true);
    }

    /// Where `key`'s node is, in the layout's units.
    pub fn place_of(&self, key: &str) -> Option<[f32; 2]> {
        self.view.place_of(key)
    }

    /// A wheel notch over the canvas.
    pub fn notch(&self) {
        self.view.notch();
    }

    /// Where the world's origin is on the canvas.
    pub fn offset(&self) -> [f64; 2] {
        self.view.camera().offset
    }

    /// Whether the front's node is on the canvas.
    pub fn front_shown(&self) -> bool {
        self.view.front_shown()
    }

    /// The world point in the middle of the canvas, and the zoom.
    pub fn middle(&self) -> ([f32; 2], f64) {
        self.view.middle()
    }

    /// Whether the view is what is shown fitted to the canvas as it is now.
    pub fn at_fit(&self) -> bool {
        self.view.at_fit()
    }

    /// Whether the view differs from the fit of the nodes alone, and whether it keeps every name
    /// the fit keeps on the canvas.
    pub fn names_kept(&self) -> (bool, bool) {
        self.view.names_kept()
    }

    /// Whether it shows the vault's last answer.
    pub fn landed(&self) -> bool {
        loading::shown(&self.holder) && self.answered.get() == self.asked.get()
    }

    /// Whether it shows the vault's last answer, its layout settled.
    pub fn laid_out(&self) -> bool {
        self.landed() && self.view.settled()
    }

    /// The layout's frames landed since the last change.
    pub fn frames(&self) -> usize {
        self.view.frames()
    }

    /// How long the answers since the last call took to land on the main loop, in ms, and how
    /// much of that was the diff.
    pub fn take_landing_ms(&self) -> (f64, f64) {
        self.landed_at.take();
        (self.landing_ms.replace(0.0), self.diff_ms.replace(0.0))
    }

    /// How many questions went to the vault so far.
    pub fn questions(&self) -> usize {
        self.questions.get()
    }

    /// When the first answer since [`GraphTab::take_landing_ms`] landed.
    pub fn landed_at(&self) -> Option<std::time::Instant> {
        self.landed_at.get()
    }

    /// The canvas's frame clock, once it is on screen.
    pub fn frame_clock(&self) -> Option<gdk::FrameClock> {
        self.view.frame_clock()
    }

    /// Input `k` of a run, as the pointer gives it: a pan, a zoom or a hover in turn.
    pub fn bench_input(&self, k: usize) {
        self.view.bench_input(k);
    }

    /// The serial of the last view asked of the worker, and of the picture shown.
    pub fn serials(&self) -> (u64, u64) {
        self.view.serials()
    }

    /// How many pixels of the picture shown anything covers.
    pub fn inked(&self) -> usize {
        self.view.inked()
    }

    /// The pointer off every node.
    pub fn bench_unhover(&self) {
        self.view.bench_unhover();
    }

    /// Node `k`, wrapping round, made the file in front.
    pub fn bench_front(&self, k: usize) {
        self.view.bench_front(k);
    }

    /// The file in front put back.
    pub fn bench_set_front(&self, front: Option<String>) {
        self.view.set_front(front);
    }

    /// How long each frame drawn since the last call took, in ms.
    pub fn take_paints(&self) -> Vec<f64> {
        self.view.take_paints()
    }

    /// How long the worker took to draw each picture shown since the last call, in ms.
    pub fn take_draws(&self) -> Vec<f64> {
        self.view.take_draws()
    }

    /// When a picture of what is shown was first on screen.
    pub fn shown_at(&self) -> Option<std::time::Instant> {
        self.view.shown_at()
    }

    pub fn node_count(&self) -> usize {
        self.view.graph().nodes.len()
    }

    pub fn worker_life(&self) -> Option<std::sync::Weak<impl Sized + use<>>> {
        self.view.worker_life()
    }
}

#[cfg(test)]
mod tests {
    use super::{Ask, Asking};

    /// One question on its way at a time: those asked meanwhile wait as one, for what each was
    /// for, and the answer on its way gives way to it.
    #[test]
    fn questions_asked_meanwhile_wait_as_one() {
        let mut asking = Asking::default();
        assert_eq!(asking.ask(Ask::Again), Some(Ask::Again));
        // A burst of saves.
        for _ in 0..5 {
            assert_eq!(asking.ask(Ask::Again), None);
        }
        assert_eq!(asking.answered(), Some(Ask::Again));
        assert_eq!(asking.answered(), None);
        // A grow on its way keeps its node to slide out of, and a fresh start wins.
        assert_eq!(
            asking.ask(Ask::Grow("a.md".into())),
            Some(Ask::Grow("a.md".into()))
        );
        asking.ask(Ask::Again);
        assert_eq!(asking.answered(), Some(Ask::Grow("a.md".into())));
        asking.ask(Ask::Fresh);
        asking.ask(Ask::Again);
        assert_eq!(asking.answered(), Some(Ask::Fresh));
        assert_eq!(asking.answered(), None);
    }
}

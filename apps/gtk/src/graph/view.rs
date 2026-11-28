//! The graph's canvas (DESIGN.md, Graph): the links and nodes as the layout's thread drew them,
//! the names on top, and the input that moves round it, the keyboard's included: the arrows move
//! it from node to node, Enter opens the node it is on, and typing starts the pane's find bar,
//! whose query hides the nodes it does not answer.
//!
//! The canvas owns the [`Graph`] and where each of its nodes is. Every change to what it shows
//! goes through [`GraphView::apply`], into the graph and the layout's [`Worker`] together, so the
//! two keep their nodes in the same order. The find bar's query hides nodes rather than taking
//! them out ([`GraphView::set_filter`]), so a hidden node keeps its place and index, and comes
//! back where it was once the query is gone. With animations on the worker moves the layout on its
//! own clock and the canvas shows the newest places at each frame, so the nodes settle as they
//! are watched; with them off it settles in one go. How the canvas wants the graph drawn, its
//! camera, size and what is lit, goes to the worker as each frame is drawn, and until a picture
//! of that comes back the last one is moved and scaled to the camera (user decision 2026-11-21),
//! so panning, zooming and the pointer never wait on the worker. A picture that lights another
//! node crossfades in over the one shown (user decision 2026-11-22), as one of the still layout
//! at another zoom does, and a picture of a camera the reader moved reaches [`OVERSCAN`] past the
//! canvas's edges, so a pan or a zoom out finds it drawn there meanwhile. The names follow the
//! picture on screen, placed best first wherever they overlap none placed before.

use std::cell::{Cell, RefCell};
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk, pango};

use super::camera::{self, Arrow, Camera};
use super::model::{self, Changes, Graph, Paint};
use super::raster::{self, Colours, Light, Rgba};
use super::worker::{Cmd, Picture, Worker};
use crate::theme;
use accent_core::graph::layout::Spread;

/// The most names drawn in a frame, a whole vault zoomed in included.
const LABELS_MAX: usize = 400;
/// The most names kept laid out: past it only those drawn in the last frame are kept.
const LABELS_KEPT: usize = 4 * LABELS_MAX;
/// The widest a name is drawn before it is ellipsized, in pixels.
const LABEL_WIDTH: i32 = 160;
/// How far a name's backdrop reaches past its text, across and down, and how round its corners
/// are, in pixels: less across than the gap before the disc, which it never covers.
const BACKDROP_PAD: [f32; 2] = [2.0, 0.0];
/// How far right of its disc a name starts, in pixels.
const NAME_GAP: f64 = 3.0;
const BACKDROP_RADIUS: f32 = 4.0;
/// How far a wheel notch pans, in pixels.
const NOTCH: f64 = 64.0;
/// How long a new picture crossfades in over the one shown, in ms: quicker than the app's other
/// fades, since the pointer brings a new one at every node (user decision 2026-11-22).
const FADE_MS: u32 = 150;
/// How long the lit node stays lit after the pointer leaves it, so moving from node to node goes
/// from one neighbourhood straight to the next (user decision 2026-11-22).
const LINGER: Duration = Duration::from_millis(150);
/// How far past each edge a picture of a camera the reader moved is drawn, as a share of the
/// canvas's width and height: a pan of an eighth of the canvas, or a zoom step out from 90 % up
/// round any point and from 50 % up round the middle, still finds the picture there until the
/// next one lands.
const OVERSCAN: f64 = 0.125;

/// A press and whether it is still a click: where it went down and the node under it.
#[derive(Clone, Copy)]
pub struct Press {
    at: [f64; 2],
    node: Option<usize>,
    slop: f64,
}

/// A drag under way: from where, the node it holds or none for a pan, and how far it has
/// panned, `None` while it is still within a click's slop.
struct Drag {
    from: [f64; 2],
    node: Option<String>,
    panned: Option<[f64; 2]>,
}

/// What a press on a node asks of the tab: open its file, and keep it for a double click.
type Open = dyn Fn(usize, bool);

/// What a key typed over the canvas asks of the tab: the find bar opened, the key forwarded to it.
type Typed = dyn Fn(&gtk::EventControllerKey);

/// A node's name laid out, and the frame it was last drawn in.
pub struct Label {
    layout: pango::Layout,
    drawn: u64,
}

/// The names a fit keeps ([`GraphView::fit_names`]), and the generation, places and canvas's size
/// they were placed for.
pub struct Fit {
    generation: u64,
    at: Vec<[f32; 2]>,
    size: [f64; 2],
    names: Vec<(usize, f64)>,
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct GraphView {
        pub graph: RefCell<Graph>,
        /// Where each node is, in the layout's units, in the graph's order.
        pub at: RefCell<Vec<[f32; 2]>>,
        /// Places the layout settled in one go, which the worker draws once the names a fit keeps
        /// are worked out for them, the picture shown and `at` staying as they are until then.
        pub naming: RefCell<Option<Vec<[f32; 2]>>>,
        pub camera: Cell<Camera>,
        /// The node lit: the one under the pointer, kept [`LINGER`] once the pointer left it.
        pub hover: Cell<Option<usize>>,
        /// The node under the pointer, for the cursor, and the wait before the lit node goes.
        pub under: Cell<Option<usize>>,
        pub linger: RefCell<Option<glib::SourceId>>,
        /// The file in front of the window, drawn in the accent, by key: it is no node until the
        /// answer holding it lands.
        pub front: RefCell<Option<String>>,
        /// The node the keyboard is on, by key, ringed while the canvas has the keyboard.
        pub current: RefCell<Option<String>>,
        /// The keys of the nodes the find bar's query leaves shown, none without a query, and
        /// whether each node is shown, in the graph's order: one hidden is neither drawn nor
        /// found, and keeps its place in the layout.
        pub filter: RefCell<Option<HashSet<String>>>,
        pub mask: RefCell<Vec<bool>>,
        /// The view from before the query, put back once it is gone.
        pub before: Cell<Option<Camera>>,
        /// The node a find bar's step went to, by key, kept in the middle while the layout
        /// settles, until the camera is moved otherwise.
        pub follow: RefCell<Option<String>>,
        /// Counts the changes sent to the layout, so only places of what is shown land.
        pub generation: Cell<u64>,
        pub worker: RefCell<Option<Worker>>,
        /// How far apart the layout spreads the nodes, a new worker's too, and whether each link
        /// has an arrow's head.
        pub spread: Cell<Spread>,
        pub arrows: Cell<bool>,
        pub ticking: RefCell<Option<gtk::TickCallbackId>>,
        /// Whether the places shown are the settled layout of what is shown.
        pub settled: Cell<bool>,
        /// The last picture of the graph the worker drew, and the last view asked of it with
        /// its serial, which counts the views asked.
        pub picture: RefCell<Option<Picture>>,
        pub asked: RefCell<Option<raster::View>>,
        pub serial: Cell<u64>,
        /// The picture shown before the last, crossfading out under it while `fade` runs, and
        /// how far the crossfade has got, eased.
        pub from: RefCell<Option<Picture>>,
        pub fade: RefCell<Option<adw::TimedAnimation>>,
        pub progress: Cell<f64>,
        /// Whether the layout has placed the nodes since it started over: until then they are
        /// all in one spot, and nothing is drawn.
        pub placed: Cell<bool>,
        /// The node a drag holds, by key.
        pub dragging: RefCell<Option<String>>,
        /// Each name laid out once, by the node's key, until the style changes, and a count of
        /// the frames whose names were drawn.
        pub labels: RefCell<HashMap<String, Label>>,
        pub frame: Cell<u64>,
        /// The names drawn in the last frame, by key, in the order placed: the next frame places
        /// them first, so they stay while the nodes move.
        pub shown: RefCell<Vec<String>>,
        /// The nodes best-linked first, and the generation they are of.
        pub by_degree: RefCell<(u64, Vec<usize>)>,
        /// A character's width and a line's height in the names' font, in pixels, until the
        /// style changes.
        pub metrics: Cell<Option<[f64; 2]>>,
        /// The names the last fit kept, until the places, the canvas's size, the generation or
        /// the names' style change.
        pub fit: RefCell<Option<Fit>>,
        pub press: Cell<Option<Press>>,
        /// The pan a wheel notch eases towards: from where to where.
        pub easing: Cell<([f64; 2], [f64; 2])>,
        pub wheel: RefCell<Option<adw::TimedAnimation>>,
        pub open: RefCell<Option<Rc<Open>>>,
        pub typed: RefCell<Option<Rc<Typed>>>,
        pub zoomed: RefCell<Option<Rc<dyn Fn()>>>,
        /// The canvas's size at its last allocation, whether a new one waits to be looked at once
        /// allocation is done, and whether the file in front is then followed.
        pub size: Cell<[f64; 2]>,
        pub resizing: Cell<bool>,
        pub refollow: Cell<bool>,
        /// How many of the layout's frames have landed since the last change, for the drill.
        #[cfg(feature = "bench")]
        pub frames: Cell<usize>,
        /// How long each frame took to draw, for the drill.
        #[cfg(feature = "bench")]
        pub painted: RefCell<Vec<f64>>,
        /// How long the worker took to draw each picture shown, for the drill.
        #[cfg(feature = "bench")]
        pub draws: RefCell<Vec<f64>>,
        /// When a picture of what is shown was first on screen, for the drill.
        #[cfg(feature = "bench")]
        pub shown_at: Cell<Option<std::time::Instant>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for GraphView {
        const NAME: &'static str = "AccentGraph";
        type Type = super::GraphView;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for GraphView {}

    impl WidgetImpl for GraphView {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            #[cfg(feature = "bench")]
            let t = std::time::Instant::now();
            let _drew = self.obj().paint(snapshot);
            #[cfg(feature = "bench")]
            if _drew {
                self.painted
                    .borrow_mut()
                    .push(t.elapsed().as_secs_f64() * 1000.0);
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);
            self.obj().resized();
        }
    }
}

glib::wrapper! {
    /// The canvas the Graph tab shows its nodes on.
    pub struct GraphView(ObjectSubclass<imp::GraphView>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl GraphView {
    pub fn new() -> GraphView {
        let view: GraphView = glib::Object::builder()
            .property("accessible-role", gtk::AccessibleRole::Group)
            .property("focusable", true)
            .property("hexpand", true)
            .property("vexpand", true)
            .build();
        view.update_property(&[gtk::accessible::Property::Label("Graph")]);
        view.wire_pointer();
        view.wire_wheel();
        view.wire_keys();
        view.wire_fade();
        view
    }

    pub fn graph(&self) -> std::cell::Ref<'_, Graph> {
        self.imp().graph.borrow()
    }

    pub fn graph_mut(&self) -> std::cell::RefMut<'_, Graph> {
        self.imp().graph.borrow_mut()
    }

    /// What a press on a node does: `keep` for the second press of a double click.
    pub fn connect_open(&self, f: impl Fn(usize, bool) + 'static) {
        self.imp().open.replace(Some(Rc::new(f)));
    }

    /// What a key that types text does: the find bar takes it.
    pub fn connect_typed(&self, f: impl Fn(&gtk::EventControllerKey) + 'static) {
        self.imp().typed.replace(Some(Rc::new(f)));
    }

    /// Hear a pan or a zoom, for the zoom readout.
    pub fn connect_zoomed(&self, f: impl Fn() + 'static) {
        self.imp().zoomed.replace(Some(Rc::new(f)));
    }

    /// Show what `changes` change, the nodes staying in place and the new ones placed beside the
    /// node they slide out of, and set the layout moving. `next` is the graph they leave where
    /// that was made ready already, the roots aside.
    pub fn apply(&self, changes: &Changes, next: Option<Graph>) {
        let imp = self.imp();
        if changes.is_empty() && changes.edges == imp.graph.borrow().edges {
            return;
        }
        {
            let mut at = imp.at.borrow_mut();
            for &i in &changes.removed {
                at.swap_remove(i);
            }
            for (_, near) in &changes.added {
                let near = near.and_then(|n| at.get(n).copied());
                at.push(near.unwrap_or_default());
            }
        }
        match next {
            Some(mut next) => {
                let mut graph = imp.graph.borrow_mut();
                next.roots = std::mem::take(&mut graph.roots);
                *graph = next;
            }
            None => imp.graph.borrow_mut().apply(changes),
        }
        let added = changes.added.iter().map(|(_, near)| *near).collect();
        self.send(changes.removed.clone(), added);
    }

    /// Send the graph as it is to the layout as the next generation, `removed` and `added` its
    /// nodes' change, with whether each is shown, and set the layout moving.
    fn send(&self, removed: Vec<usize>, added: Vec<Option<usize>>) {
        let imp = self.imp();
        imp.hover.set(None);
        let generation = imp.generation.get() + 1;
        imp.generation.set(generation);
        imp.settled.set(false);
        imp.naming.take();
        #[cfg(feature = "bench")]
        {
            imp.frames.set(0);
            imp.shown_at.set(None);
        }
        let (links, heads, paints, shown) = {
            let graph = imp.graph.borrow();
            let paints = graph.nodes.iter().map(|n| model::paint_of(n.kind));
            let shown = model::shown(&graph.nodes, imp.filter.borrow().as_ref());
            (
                graph.links.clone(),
                graph.heads.clone(),
                paints.collect(),
                shown,
            )
        };
        imp.mask.replace(shown.clone());
        let animate = self.animations();
        imp.worker
            .borrow_mut()
            .get_or_insert_with(|| Worker::start(imp.spread.get()))
            .send(Cmd::Change {
                generation,
                removed,
                added,
                links,
                heads,
                paints,
                shown,
                animate,
            });
        // Along with the change, so its first frame is drawn already.
        self.ask();
        self.run();
        self.queue_draw();
    }

    /// Start over with nothing shown and a cold layout, fitted again, the roots kept: for what
    /// shows a different part of the vault, so it is laid out afresh.
    pub fn restart(&self) {
        let imp = self.imp();
        imp.worker.replace(None);
        let roots = std::mem::take(&mut imp.graph.borrow_mut().roots);
        imp.graph.replace(Graph::default());
        imp.graph.borrow_mut().roots = roots;
        imp.at.borrow_mut().clear();
        imp.naming.take();
        imp.mask.borrow_mut().clear();
        imp.hover.set(None);
        imp.dragging.take();
        // Through the setter, so the zoom readout says Fit again.
        self.set_camera(Camera::default());
        // The view from before a query held now is the fit of the graph laid out afresh.
        if imp.before.get().is_some() {
            imp.before.set(Some(Camera::default()));
        }
        imp.placed.set(false);
        imp.picture.take();
        imp.from.take();
        imp.asked.take();
    }

    fn animations(&self) -> bool {
        self.settings().is_gtk_enable_animations()
    }

    /// Show only the nodes keyed in `keys`, the rest hidden with their links where they are, or
    /// every node for none: the layout settles what is shown round one another, a node the graph
    /// gains meanwhile hidden until `keys` names it. With `fit` the view is fitted to what is
    /// shown, and once there is no query the view from before it is put back (user decision
    /// 2026-11-23).
    pub fn set_filter(&self, keys: Option<HashSet<String>>, fit: bool) {
        let imp = self.imp();
        let (was, now) = (imp.filter.borrow().is_some(), keys.is_some());
        if *imp.filter.borrow() != keys {
            imp.filter.replace(keys);
            let shown = model::shown(&imp.graph.borrow().nodes, imp.filter.borrow().as_ref());
            if *imp.mask.borrow() != shown {
                self.send(Vec::new(), Vec::new());
            }
        }
        match (was, now) {
            (false, true) => imp.before.set(Some(self.camera())),
            (true, false) => {
                if let Some(before) = imp.before.take() {
                    self.set_camera(before);
                }
            }
            _ => {}
        }
        if fit && now {
            self.fit();
        }
    }

    /// Whether node `i` is shown, not hidden by the find bar's query.
    fn visible(&self, i: usize) -> bool {
        self.imp().mask.borrow().get(i).copied().unwrap_or(false)
    }

    /// Take the layout's frames from the next frame of the canvas's on, until it settles.
    fn run(&self) {
        if self.imp().ticking.borrow().is_some() {
            return;
        }
        let id = self.add_tick_callback(|view, _| view.tick());
        self.imp().ticking.replace(Some(id));
    }

    /// A frame of the canvas: the newest places the layout reached and the newest picture
    /// shown, where they are of what is shown, until it has settled and the picture is of the
    /// last view asked.
    fn tick(&self) -> glib::ControlFlow {
        let imp = self.imp();
        let frame = match imp.worker.borrow().as_ref() {
            Some(worker) => worker.take(),
            None => {
                imp.ticking.take();
                return glib::ControlFlow::Break;
            }
        };
        let Some(frame) = frame else {
            return glib::ControlFlow::Continue;
        };
        let current =
            frame.generation == imp.generation.get() && frame.at.len() == imp.at.borrow().len();
        // Places to name: their fit's names are asked for before the worker draws them.
        if frame.naming {
            if current {
                imp.naming.replace(Some(frame.at));
                self.ask();
            }
            if let Some(worker) = imp.worker.borrow().as_ref() {
                worker.named();
            }
            return glib::ControlFlow::Continue;
        }
        if !current {
            return glib::ControlFlow::Continue;
        }
        imp.at.replace(frame.at);
        imp.naming.take();
        imp.settled.set(frame.settled);
        imp.placed.set(true);
        self.follow();
        if frame.settled {
            imp.follow.take();
        }
        #[cfg(feature = "bench")]
        if frame.moved {
            imp.frames.set(imp.frames.get() + 1);
        }
        if let Some(picture) = frame.picture {
            if imp.dragging.borrow().is_none() {
                let camera = imp.camera.get();
                imp.camera
                    .set(camera.landed(picture.camera, picture.size, self.size()));
            }
            #[cfg(feature = "bench")]
            imp.draws.borrow_mut().push(picture.ms);
            self.land(picture, frame.settled);
        }
        self.queue_draw();
        let current = (imp.picture.borrow().as_ref()).is_some_and(|p| p.serial == imp.serial.get());
        if frame.settled && current && imp.dragging.borrow().is_none() {
            imp.ticking.take();
            return glib::ControlFlow::Break;
        }
        glib::ControlFlow::Continue
    }

    /// Keep the node a step went to in the middle as the layout moves it, unless a drag holds one.
    fn follow(&self) {
        let imp = self.imp();
        let key = imp.follow.borrow().clone();
        let i = key.and_then(|key| self.graph().index_of(&key));
        let p = i.and_then(|i| imp.at.borrow().get(i).copied());
        if let Some(p) = p.filter(|_| imp.dragging.borrow().is_none()) {
            let mut camera = self.camera();
            camera.centre(p, self.size());
            self.put_camera(camera);
        }
    }

    /// Show `picture`, crossfading to it from the one shown where it lights another node or, the
    /// layout `still`, shows it at another zoom: a moving layout's pictures are not faded, which
    /// would trail its nodes. One landing while a crossfade is less than half way takes the place
    /// of its end, and one landing later starts it again from that end, so the canvas never jumps
    /// by more than half a crossfade.
    fn land(&self, picture: Picture, still: bool) {
        let imp = self.imp();
        let Some(shown) = imp.picture.replace(None) else {
            imp.picture.replace(Some(picture));
            return;
        };
        let differs =
            shown.lit != picture.lit || (still && shown.camera.zoom != picture.camera.zoom);
        let early = imp.from.borrow().is_some() && imp.progress.get() < 0.5;
        imp.picture.replace(Some(picture));
        if differs && !early {
            imp.from.replace(Some(shown));
            imp.progress.set(0.0);
            // With animations off it skips to its end at once, and nothing fades.
            let fade = imp.fade.borrow().clone();
            if let Some(fade) = fade {
                fade.play();
            }
        }
    }

    /// The crossfade between two pictures, eased out as libadwaita's fades are.
    fn wire_fade(&self) {
        let target = adw::CallbackAnimationTarget::new(glib::clone!(
            #[weak(rename_to = view)]
            self,
            move |t| {
                view.imp().progress.set(t);
                view.queue_draw();
            }
        ));
        let fade = adw::TimedAnimation::new(self, 0.0, 1.0, FADE_MS, target);
        fade.set_easing(adw::Easing::EaseOutCubic);
        fade.connect_done(glib::clone!(
            #[weak(rename_to = view)]
            self,
            move |_| {
                view.imp().from.take();
                view.queue_draw();
            }
        ));
        self.imp().fade.replace(Some(fade));
    }

    /// Hold node `key` under canvas point `at`, as a drag does: its neighbours follow it as the
    /// layout steps, and with animations off it moves alone.
    fn hold(&self, key: &str, at: [f64; 2]) {
        let imp = self.imp();
        let Some(i) = imp.graph.borrow().index_of(key) else {
            return;
        };
        let world = self.camera().to_world(at);
        if let Some(place) = imp.at.borrow_mut().get_mut(i) {
            *place = world;
        }
        if imp.dragging.replace(Some(key.to_string())).is_none() {
            self.set_cursor_from_name(Some("grabbing"));
        }
        if let Some(worker) = imp.worker.borrow().as_ref() {
            worker.send(Cmd::Pin(i, world));
        }
        self.run();
        self.queue_draw();
    }

    /// The drag let its node go, which settles back with the rest.
    fn let_go(&self) {
        let imp = self.imp();
        let Some(key) = imp.dragging.take() else {
            return;
        };
        self.set_cursor_from_name(Some("pointer"));
        if let (Some(i), Some(worker)) = (
            imp.graph.borrow().index_of(&key),
            imp.worker.borrow().as_ref(),
        ) {
            worker.send(Cmd::Unpin(i));
            // With animations off the node moved alone, and the rest settle round it at once.
            if !self.animations() {
                worker.send(Cmd::Settle);
            }
        }
        imp.settled.set(false);
        self.run();
    }

    /// Spread the nodes as `spread` says: the layout moves them to the new spacing.
    pub fn set_spread(&self, spread: Spread) {
        let imp = self.imp();
        if imp.spread.replace(spread) == spread {
            return;
        }
        if let Some(worker) = imp.worker.borrow().as_ref() {
            worker.send(Cmd::Spread(spread));
        }
        // No frame comes for no nodes.
        if !imp.at.borrow().is_empty() {
            imp.settled.set(false);
            self.run();
        }
    }

    /// Draw each link with an arrow's head at the node it names, or with none.
    pub fn set_arrows(&self, arrows: bool) {
        if self.imp().arrows.replace(arrows) != arrows {
            self.queue_draw();
        }
    }

    pub fn arrows(&self) -> bool {
        self.imp().arrows.get()
    }

    /// Draw the file keyed `key` in the accent, or none, and follow it there.
    pub fn set_front(&self, key: Option<String>) {
        let imp = self.imp();
        if *imp.front.borrow() == key {
            return;
        }
        imp.front.replace(key);
        self.queue_draw();
        self.follow_front();
    }

    /// Where the file in front is, in the layout's units, once the layout has placed it and
    /// while it is shown.
    fn front_at(&self) -> Option<[f32; 2]> {
        let imp = self.imp();
        let i = (imp.front.borrow().as_deref()).and_then(|key| self.graph().index_of(key))?;
        if !self.visible(i) {
            return None;
        }
        let at = imp.at.borrow().get(i).copied();
        at.filter(|_| imp.placed.get())
    }

    /// A graph the reader moved eases over to put the file in front in the middle where it is off
    /// the canvas, at once with animations off, and a fitted one stays as it is (user decision
    /// 2026-11-22).
    fn follow_front(&self) {
        let imp = self.imp();
        let wheel = imp.wheel.borrow().clone();
        if let (Some(p), Some(wheel)) = (self.front_at(), wheel)
            && !self.camera().fitting
            && !self.shows(p, self.size())
        {
            let mut camera = self.camera();
            camera.centre(p, self.size());
            imp.easing.set((self.camera().offset, camera.offset));
            wheel.play();
        }
    }

    /// Whether world point `p` is on a canvas of `size`, [`camera::MARGIN`] inside its edges.
    fn shows(&self, p: [f32; 2], size: [f64; 2]) -> bool {
        let s = self.camera().to_screen(p);
        let inside = |v: f64, max: f64| (camera::MARGIN..=max - camera::MARGIN).contains(&v);
        inside(s[0], size[0]) && inside(s[1], size[1])
    }

    /// The canvas has a new size. A fitted view is fitted to it again, and one the reader moved
    /// keeps the world point in its middle in the middle, the view from before a query and an ease
    /// under way with it (user decision 2026-11-25), before the frame draws at the new size. The
    /// file in front that a narrower canvas leaves off it is then followed, as a change of the
    /// file in front is. A shorter one is not, which the find bar sliding in makes it while its
    /// match is kept in the middle. GTK says the pointer left a widget only as the pointer moves
    /// or the widget leaves the screen, so a node lit as the canvas shrinks from under the pointer
    /// goes dark too, both looked at once allocation is done.
    fn resized(&self) {
        let imp = self.imp();
        let size = self.size();
        let was = imp.size.replace(size);
        if was == size {
            return;
        }
        let narrower = size[0] < was[0];
        if narrower && self.front_at().is_some_and(|p| self.shows(p, was)) {
            imp.refollow.set(true);
        }
        let camera = imp.camera.get();
        imp.camera.set(match camera.fitting {
            true => self.fitted(),
            false => camera.recentred(was, size),
        });
        if let Some(before) = imp.before.get().filter(|c| !c.fitting) {
            imp.before.set(Some(before.recentred(was, size)));
        }
        let (from, to) = imp.easing.get();
        let moved = |offset| Camera { offset, ..camera }.recentred(was, size).offset;
        imp.easing.set((moved(from), moved(to)));
        self.queue_draw();
        if imp.resizing.replace(true) {
            return;
        }
        let view = self.downgrade();
        glib::idle_add_local_once(move || {
            let Some(view) = view.upgrade() else {
                return;
            };
            let imp = view.imp();
            imp.resizing.set(false);
            if imp.under.get().is_some() && !view.has_pointer() {
                view.hover(None);
            }
            if imp.refollow.take() {
                view.follow_front();
            }
        });
    }

    /// Whether the pointer is over the canvas now, asked of the window's surface.
    fn has_pointer(&self) -> bool {
        let Some(native) = self.native() else {
            return false;
        };
        let pointer = self
            .display()
            .default_seat()
            .and_then(|seat| seat.pointer());
        let at =
            (native.surface().zip(pointer)).and_then(|(surface, p)| surface.device_position(&p));
        let Some((x, y, _)) = at else {
            return false;
        };
        let (dx, dy) = native.surface_transform();
        let at = graphene::Point::new((x - dx) as f32, (y - dy) as f32);
        (native.compute_point(self, &at)).is_some_and(|p| self.contains(p.x().into(), p.y().into()))
    }

    /// A file or a folder moved: its nodes keep their places under the new keys.
    pub fn rename(&self, from: &str, to: &str) {
        let imp = self.imp();
        imp.graph.borrow_mut().rename(from, to);
        if let Some(keys) = imp.filter.borrow_mut().as_mut() {
            let moved = keys
                .drain()
                .map(|k| model::moved(&k, from, to).unwrap_or(k));
            *keys = moved.collect();
        }
        for key in [&imp.current, &imp.front, &imp.follow] {
            let moved = key.borrow().as_deref().map(|k| model::moved(k, from, to));
            if let Some(Some(moved)) = moved {
                key.replace(Some(moved));
            }
        }
        imp.labels.borrow_mut().clear();
        imp.fit.take();
        self.queue_draw();
    }

    /// Put the keyboard on node `key`, said to a screen reader as its name and links, and
    /// `centre` it, as a find bar's step does, kept there while the layout settles, or else keep
    /// it on the canvas.
    pub fn set_current(&self, key: &str, centre: bool) {
        let imp = self.imp();
        let (i, said) = {
            let graph = imp.graph.borrow();
            let Some(i) = graph.index_of(key) else {
                return;
            };
            let links = graph.adjacency[i].len();
            let label = model::label(&graph.nodes[i]).to_string();
            (
                i,
                match links {
                    1 => format!("{label}, 1 link"),
                    n => format!("{label}, {n} links"),
                },
            )
        };
        imp.current.replace(Some(key.to_string()));
        self.update_property(&[gtk::accessible::Property::Description(&said)]);
        let Some(p) = imp.at.borrow().get(i).copied() else {
            return;
        };
        if centre || !self.shows(p, self.size()) {
            let mut camera = self.camera();
            camera.centre(p, self.size());
            camera.fitting = false;
            self.set_camera(camera);
        }
        if centre && !imp.settled.get() {
            imp.follow.replace(Some(key.to_string()));
        }
        self.queue_draw();
    }

    /// An arrow from the node the keyboard is on: to the nearest node shown it links to that way,
    /// else the nearest node shown that way at all. The first press puts the keyboard on the file
    /// in front.
    fn arrow(&self, arrow: Arrow) {
        let imp = self.imp();
        let next = {
            let graph = imp.graph.borrow();
            let at = imp.at.borrow();
            let index = |key: &RefCell<Option<String>>| {
                let i = (key.borrow().as_deref()).and_then(|k| graph.index_of(k));
                i.filter(|&i| self.visible(i))
            };
            let next = match index(&imp.current) {
                None => index(&imp.front).or_else(|| (0..at.len()).find(|&i| self.visible(i))),
                Some(i) => {
                    let near = (graph.adjacency[i].iter())
                        .filter(|&&j| self.visible(j))
                        .map(|&j| (j, at[j]));
                    camera::step(at[i], arrow, near).or_else(|| {
                        let all = (0..at.len()).filter(|&j| j != i && self.visible(j));
                        camera::step(at[i], arrow, all.map(|j| (j, at[j])))
                    })
                }
            };
            next.map(|i| graph.nodes[i].key.clone())
        };
        if let Some(key) = next {
            self.set_current(&key, false);
        }
    }

    /// Open the node the keyboard is on, as a single click does, while it is shown.
    fn open_current(&self) {
        let i = (self.imp().current.borrow().as_deref()).and_then(|k| self.graph().index_of(k));
        let i = i.filter(|&i| self.visible(i));
        let open = self.imp().open.borrow().clone();
        if let (Some(i), Some(open)) = (i, open) {
            open(i, false);
        }
    }

    /// The arrows, Enter, and a key that types text, which opens the find bar on it; every other
    /// key goes on to the window, Escape to the find bar.
    fn wire_keys(&self) {
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = view)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |keys, key, _, state| view.key(keys, key, state)
        ));
        self.add_controller(keys);
        // The ring round the node the keyboard is on shows only while the canvas has it.
        let focus = gtk::EventControllerFocus::new();
        focus.connect_enter(glib::clone!(
            #[weak(rename_to = view)]
            self,
            move |_| view.queue_draw()
        ));
        focus.connect_leave(glib::clone!(
            #[weak(rename_to = view)]
            self,
            move |_| view.queue_draw()
        ));
        self.add_controller(focus);
    }

    fn key(
        &self,
        keys: &gtk::EventControllerKey,
        key: gdk::Key,
        state: gdk::ModifierType,
    ) -> glib::Propagation {
        let held = gdk::ModifierType::CONTROL_MASK
            | gdk::ModifierType::ALT_MASK
            | gdk::ModifierType::SUPER_MASK
            | gdk::ModifierType::META_MASK;
        if state.intersects(held) {
            return glib::Propagation::Proceed;
        }
        let arrow = match key {
            gdk::Key::Left | gdk::Key::KP_Left => Some(Arrow::Left),
            gdk::Key::Right | gdk::Key::KP_Right => Some(Arrow::Right),
            gdk::Key::Up | gdk::Key::KP_Up => Some(Arrow::Up),
            gdk::Key::Down | gdk::Key::KP_Down => Some(Arrow::Down),
            _ => None,
        };
        if let Some(arrow) = arrow {
            self.arrow(arrow);
            return glib::Propagation::Stop;
        }
        if matches!(
            key,
            gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter
        ) {
            self.open_current();
            return glib::Propagation::Stop;
        }
        // A dead key starts a composed letter, which the find bar's entry finishes.
        use glib::translate::IntoGlib;
        let dead = (0xfe50..=0xfe8f).contains(&key.into_glib());
        let text = key.to_unicode().is_some_and(|c| !c.is_control());
        let typed = self.imp().typed.borrow().clone();
        match (typed, text || dead) {
            (Some(typed), true) => {
                typed(keys);
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        }
    }

    /// The names are laid out again in the new style, and everything drawn in its colours.
    pub fn restyle(&self) {
        self.imp().labels.borrow_mut().clear();
        self.imp().metrics.set(None);
        self.imp().fit.take();
        self.queue_draw();
    }

    pub fn camera(&self) -> Camera {
        self.imp().camera.get()
    }

    /// Move the camera, ending an ease under way where it has got to, so a pan, a zoom or a step
    /// made while the graph eases over is not undone by the ease's next frames, and ending a
    /// step's following of its node. Pausing changes no value, where skipping or resetting the
    /// ease would move the camera once more.
    fn set_camera(&self, camera: Camera) {
        self.imp().follow.take();
        let wheel = self.imp().wheel.borrow().clone();
        if let Some(wheel) = wheel {
            wheel.pause();
        }
        self.put_camera(camera);
    }

    /// Move the camera, as each frame of an ease does.
    fn put_camera(&self, camera: Camera) {
        self.imp().camera.set(camera);
        self.queue_draw();
        if let Some(zoomed) = self.imp().zoomed.borrow().clone() {
            zoomed();
        }
    }

    fn size(&self) -> [f64; 2] {
        [f64::from(self.width()), f64::from(self.height())]
    }

    /// Fitted again to what it shows, at once, and kept so as it settles.
    pub fn fit(&self) {
        self.set_camera(self.fitted());
    }

    /// What is shown fitted to the canvas with its names, as the layout's thread fits a fitting
    /// view.
    fn fitted(&self) -> Camera {
        let imp = self.imp();
        let names = self.own_fit_names();
        let (at, mask, graph) = (imp.at.borrow(), imp.mask.borrow(), imp.graph.borrow());
        let radius = |i: usize| model::radius(graph.adjacency[i].len());
        let reaches = camera::reaches(&at, &mask, &names, radius);
        Camera::fit_named(camera::shown(&at, &mask), reaches, self.size())
    }

    /// The names a fit keeps on the canvas (DESIGN.md, Graph): those placed with nothing lit at
    /// the fit of the nodes alone, so the fit follows neither the pointer, the keyboard, the file
    /// in front nor what an earlier frame showed, with the nodes at `at`. Each is a node and how
    /// many pixels its name reaches past its disc. They are placed again only once the places, the
    /// canvas's size, the generation or the names' style changed, so a still graph's frames place
    /// them once.
    fn fit_names(&self, at: &[[f32; 2]]) -> Vec<(usize, f64)> {
        let imp = self.imp();
        let graph = imp.graph.borrow();
        if at.len() != graph.nodes.len() {
            return Vec::new();
        }
        let (generation, size) = (imp.generation.get(), self.size());
        if let Some(fit) = imp.fit.borrow().as_ref()
            && (fit.generation, fit.size) == (generation, size)
            && fit.at == at
        {
            return fit.names.clone();
        }
        let alone = Camera::fit(camera::shown(at, &imp.mask.borrow()), size);
        let screen: Vec<[f64; 2]> = at.iter().map(|&p| alone.to_screen(p)).collect();
        let radius = |i: usize| {
            (f64::from(model::radius(graph.adjacency[i].len())) * alone.zoom)
                .max(camera::MIN_RADIUS)
        };
        let pad = f64::from(BACKDROP_PAD[0]);
        let placed = self.place(&graph, alone, &screen, &radius, None, true);
        let names: Vec<(usize, f64)> = (placed.into_iter())
            .map(|(i, layout)| (i, NAME_GAP + f64::from(layout.pixel_size().0) + pad))
            .collect();
        imp.fit.replace(Some(Fit {
            generation,
            at: at.to_vec(),
            size,
            names: names.clone(),
        }));
        names
    }

    /// The names a fit keeps for the places the canvas shows, none before the layout has placed
    /// them.
    fn own_fit_names(&self) -> Vec<(usize, f64)> {
        let imp = self.imp();
        match imp.placed.get() {
            true => self.fit_names(&imp.at.borrow()),
            false => Vec::new(),
        }
    }

    /// Zoomed a step in or out round the canvas's middle.
    pub fn zoom_step(&self, out: bool) {
        let size = self.size();
        self.zoom_to(
            crate::zoom::stepped_zoom(self.camera().zoom, out),
            [size[0] / 2.0, size[1] / 2.0],
        );
    }

    fn zoom_to(&self, zoom: f64, at: [f64; 2]) {
        let mut camera = self.camera();
        camera.zoom_at(crate::zoom::clamp_scale(zoom), at);
        self.set_camera(camera);
    }

    /// What the status bar's readout says: Fit while it is kept fitted, as an image's does.
    pub fn zoom_label(&self) -> String {
        let camera = self.camera();
        match camera.fitting {
            true => "Fit".to_string(),
            false => format!("{} %", (camera.zoom * 100.0).round() as i32),
        }
    }

    /// The node shown under canvas point `at`.
    fn node_at(&self, at: [f64; 2]) -> Option<usize> {
        let graph = self.imp().graph.borrow();
        let places = self.imp().at.borrow();
        let radius = |i: usize| (self.visible(i)).then(|| model::radius(graph.adjacency[i].len()));
        (places.len() == graph.nodes.len())
            .then(|| self.camera().hit(at, &places, radius))
            .flatten()
    }

    /// A press on a node opens it, the second of a double click keeps it; a drag of the
    /// background, or of anything with the middle button, pans; the pointer over a node lights
    /// it and its neighbours.
    fn wire_pointer(&self) {
        let click = gtk::GestureClick::builder()
            .button(gdk::BUTTON_PRIMARY)
            .build();
        click.connect_pressed(glib::clone!(
            #[weak(rename_to = view)]
            self,
            move |click, _, x, y| {
                // The keyboard stays on the graph, as it stays in the Files tree.
                view.grab_focus();
                view.imp().press.set(Some(Press {
                    at: [x, y],
                    node: view.node_at([x, y]),
                    slop: crate::widgets::click_slop(click),
                }));
            }
        ));
        click.connect_released(glib::clone!(
            #[weak(rename_to = view)]
            self,
            move |_, n, x, y| {
                let Some(press) = view.imp().press.take() else {
                    return;
                };
                let moved = (x - press.at[0]).hypot(y - press.at[1]);
                let open = view.imp().open.borrow().clone();
                if let (Some(i), Some(open), true) = (press.node, open, moved <= press.slop) {
                    open(i, n >= 2);
                }
            }
        ));
        self.add_controller(click);

        // The first button or a finger on a node drags the node, anywhere else pans; the middle
        // button always pans.
        let drag = gtk::GestureDrag::builder().button(0).build();
        let held = Rc::new(RefCell::new(None::<Drag>));
        drag.connect_drag_begin(glib::clone!(
            #[weak(rename_to = view)]
            self,
            #[strong]
            held,
            move |drag, x, y| {
                let button = drag.current_button();
                if !matches!(button, 0..=2) {
                    drag.set_state(gtk::EventSequenceState::Denied);
                    return;
                }
                let node = (button != 2)
                    .then(|| view.node_at([x, y]))
                    .flatten()
                    .map(|i| view.graph().nodes[i].key.clone());
                held.replace(Some(Drag {
                    from: [x, y],
                    node,
                    panned: None,
                }));
            }
        ));
        drag.connect_drag_update(glib::clone!(
            #[weak(rename_to = view)]
            self,
            #[strong]
            held,
            move |drag, dx, dy| {
                let mut held = held.borrow_mut();
                let Some(on) = held.as_mut() else {
                    return;
                };
                let was = match on.panned {
                    Some(was) => was,
                    None if dx.hypot(dy) <= crate::widgets::click_slop(drag) => return,
                    None => [0.0; 2],
                };
                on.panned = Some([dx, dy]);
                match &on.node {
                    Some(key) => view.hold(key, [on.from[0] + dx, on.from[1] + dy]),
                    None => {
                        let mut camera = view.camera();
                        camera.pan([dx - was[0], dy - was[1]]);
                        view.set_camera(camera);
                    }
                }
            }
        ));
        drag.connect_drag_end(glib::clone!(
            #[weak(rename_to = view)]
            self,
            #[strong]
            held,
            move |_, _, _| {
                held.take();
                view.let_go();
            }
        ));
        self.add_controller(drag);

        let motion = gtk::EventControllerMotion::new();
        motion.connect_motion(glib::clone!(
            #[weak(rename_to = view)]
            self,
            move |_, x, y| view.hover(view.node_at([x, y]))
        ));
        motion.connect_leave(glib::clone!(
            #[weak(rename_to = view)]
            self,
            move |_| view.hover(None)
        ));
        self.add_controller(motion);

        let pointer = crate::zoom::track_pointer(self);
        let view = self.downgrade();
        crate::zoom::zoom_on_wheel(self, gtk::PropagationPhase::Bubble, move |out| {
            if let Some(view) = view.upgrade() {
                let size = view.size();
                let at = pointer.get().unwrap_or((size[0] / 2.0, size[1] / 2.0));
                let zoom = crate::zoom::stepped_zoom(view.camera().zoom, out);
                view.zoom_to(zoom, [at.0, at.1]);
            }
        });
        let (from, to) = (self.downgrade(), self.downgrade());
        crate::zoom::zoom_on_pinch(
            self,
            move || from.upgrade().map_or(1.0, |view| view.camera().zoom),
            move |zoom, (x, y)| {
                if let Some(view) = to.upgrade() {
                    view.zoom_to(zoom, [x, y]);
                }
            },
        );
    }

    /// The pointer over `node`, or over none: a node lights at once, and the lit one stays lit
    /// [`LINGER`] after the pointer left it, unless the pointer reaches another first.
    fn hover(&self, node: Option<usize>) {
        let imp = self.imp();
        if imp.under.replace(node) != node {
            self.set_cursor_from_name(node.map(|_| "pointer"));
        }
        if node.is_some() || imp.hover.get().is_none() {
            if let Some(wait) = imp.linger.take() {
                wait.remove();
            }
            self.light(node);
        } else if imp.linger.borrow().is_none() {
            let view = self.downgrade();
            let wait = glib::timeout_add_local_once(LINGER, move || {
                if let Some(view) = view.upgrade() {
                    view.imp().linger.take();
                    view.light(None);
                }
            });
            imp.linger.replace(Some(wait));
        }
    }

    /// Light `node` and its neighbours, or none.
    fn light(&self, node: Option<usize>) {
        if self.imp().hover.replace(node) != node {
            self.queue_draw();
        }
    }

    /// The wheel and the touchpad pan, both ways: a touchpad's pixels as they come, a wheel's
    /// notch [`NOTCH`] pixels eased as a page's scroll is, at once with animations off. With
    /// Control it zooms instead (`zoom::zoom_on_wheel`).
    fn wire_wheel(&self) {
        let target = adw::CallbackAnimationTarget::new(glib::clone!(
            #[weak(rename_to = view)]
            self,
            move |t| {
                let (from, to) = view.imp().easing.get();
                let mut camera = view.camera();
                camera.offset = [
                    from[0] + (to[0] - from[0]) * t,
                    from[1] + (to[1] - from[1]) * t,
                ];
                camera.fitting = false;
                view.put_camera(camera);
            }
        ));
        let animation = adw::TimedAnimation::new(self, 0.0, 1.0, crate::widgets::WHEEL_MS, target);
        animation.set_easing(adw::Easing::EaseOutCubic);
        self.imp().wheel.replace(Some(animation));
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        wheel.connect_scroll(glib::clone!(
            #[weak(rename_to = view)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |wheel, dx, dy| {
                let state = wheel.current_event_state();
                if state.contains(crate::platform::PRIMARY_MODIFIER) {
                    return glib::Propagation::Proceed;
                }
                // Shift turns a wheel's turn sideways.
                let (dx, dy) = match state.contains(gdk::ModifierType::SHIFT_MASK) && dx == 0.0 {
                    true => (dy, 0.0),
                    false => (dx, dy),
                };
                match wheel.unit() {
                    gdk::ScrollUnit::Wheel => view.ease_pan([-dx * NOTCH, -dy * NOTCH]),
                    _ => {
                        let mut camera = view.camera();
                        camera.pan([-dx, -dy]);
                        view.set_camera(camera);
                    }
                }
                glib::Propagation::Stop
            }
        ));
        self.add_controller(wheel);
    }

    /// Pan by `by` over a notch's easing, from where an easing under way has got to and on to
    /// where it was going plus `by`.
    fn ease_pan(&self, by: [f64; 2]) {
        let imp = self.imp();
        let Some(animation) = imp.wheel.borrow().clone() else {
            return;
        };
        imp.follow.take();
        let now = self.camera().offset;
        let going = match animation.state() {
            adw::AnimationState::Playing => imp.easing.get().1,
            _ => now,
        };
        imp.easing.set((now, [going[0] + by[0], going[1] + by[1]]));
        animation.play();
    }

    /// How the canvas wants the graph drawn now, sent to the worker when it changed: its camera,
    /// size and display scale, what is lit, and the theme's colours.
    fn ask(&self) {
        let imp = self.imp();
        let size = self.size();
        if size[0] < 1.0 || size[1] < 1.0 {
            return;
        }
        // For the places the worker waits to have named, else for those shown.
        let names = match (imp.camera.get().fitting, imp.naming.borrow().as_deref()) {
            (true, Some(at)) => self.fit_names(at),
            (true, None) => self.own_fit_names(),
            (false, _) => Vec::new(),
        };
        let view = {
            let graph = imp.graph.borrow();
            let index = |key: &RefCell<Option<String>>| {
                let i = (key.borrow().as_deref()).and_then(|key| graph.index_of(key));
                i.filter(|&i| self.visible(i))
            };
            let camera = imp.camera.get();
            // The worker fits a fitting camera to what it draws and its names, which then holds
            // all of it, and draws any other OVERSCAN past each edge.
            let (camera, size) = match camera.fitting {
                true => (Camera::default(), size),
                false => {
                    let m = size.map(|side| (side * OVERSCAN).round());
                    let offset = [camera.offset[0] + m[0], camera.offset[1] + m[1]];
                    let size = [size[0] + 2.0 * m[0], size[1] + 2.0 * m[1]];
                    (Camera { offset, ..camera }, size)
                }
            };
            let surface = self.native().and_then(|n| n.surface());
            raster::View {
                camera,
                size,
                names,
                scale: surface.map_or(f64::from(self.scale_factor()), |s| s.scale()),
                lit: match imp.hover.get() {
                    Some(node) => Some(Light {
                        node,
                        dim: theme::GRAPH_DIM_ALPHA,
                    }),
                    None => index(&imp.front).map(|node| Light {
                        node,
                        dim: theme::GRAPH_FRONT_DIM_ALPHA,
                    }),
                },
                front: index(&imp.front),
                current: index(&imp.current).filter(|_| self.has_focus()),
                arrows: imp.arrows.get(),
                colours: Colours {
                    ink: rgba(self.color()),
                    lanes: std::array::from_fn(|k| rgba(crate::highlight::lane_colour(k + 1))),
                    accent: rgba(theme::accent()),
                },
            }
        };
        if imp.asked.borrow().as_ref() == Some(&view) {
            return;
        }
        let serial = imp.serial.get() + 1;
        match imp.worker.borrow().as_ref() {
            Some(worker) => worker.view(serial, view.clone()),
            None => return,
        }
        imp.serial.set(serial);
        imp.asked.replace(Some(view));
        self.run();
    }

    /// The worker's last picture of the graph, moved and scaled from the camera it was drawn at
    /// to the canvas's, crossfading in over the one before while the fade runs, then the names on
    /// top, at the places it was drawn with. Whether there was anything to draw.
    fn paint(&self, snapshot: &gtk::Snapshot) -> bool {
        self.ask();
        let imp = self.imp();
        let graph = imp.graph.borrow();
        let at = imp.at.borrow();
        let picture = imp.picture.borrow();
        let Some(picture) = picture.as_ref() else {
            return false;
        };
        if graph.nodes.is_empty() || at.len() != graph.nodes.len() || !imp.placed.get() {
            return false;
        }
        let size = self.size();
        let camera = imp.camera.get();
        snapshot.push_clip(&graphene::Rect::new(
            0.0,
            0.0,
            size[0] as f32,
            size[1] as f32,
        ));
        #[cfg(feature = "bench")]
        if picture.generation == imp.generation.get() && imp.shown_at.get().is_none() {
            imp.shown_at.set(Some(std::time::Instant::now()));
        }
        let append = |picture: &Picture| {
            let (drawn, k) = (picture.camera, camera.zoom / picture.camera.zoom);
            snapshot.append_scaled_texture(
                &picture.texture,
                gsk::ScalingFilter::Linear,
                &graphene::Rect::new(
                    (camera.offset[0] - drawn.offset[0] * k) as f32,
                    (camera.offset[1] - drawn.offset[1] * k) as f32,
                    (picture.size[0] * k) as f32,
                    (picture.size[1] * k) as f32,
                ),
            );
        };
        let from = imp.from.borrow();
        let fade = (from.as_ref()).map(|from| (from, imp.progress.get()));
        let fade = fade.filter(|&(_, t)| t < 1.0);
        match fade {
            Some((from, t)) => {
                snapshot.push_cross_fade(t);
                append(from);
                snapshot.pop();
                append(picture);
                snapshot.pop();
            }
            None => append(picture),
        }
        let screen: Vec<[f64; 2]> = at.iter().map(|&p| camera.to_screen(p)).collect();
        let radius = |i: usize| {
            (f64::from(model::radius(graph.adjacency[i].len())) * camera.zoom)
                .max(camera::MIN_RADIUS)
        };
        // The node each picture shown lights, a picture of a graph since changed lighting one it
        // may no longer hold, and its share of the canvas.
        let lit = |p: &Picture| p.lit.filter(|l| l.node < graph.nodes.len());
        let ends = match fade {
            Some((from, t)) if lit(from) != lit(picture) => {
                vec![(lit(picture), t), (lit(from), 1.0 - t)]
            }
            _ => vec![(lit(picture), 1.0)],
        };
        self.paint_labels(snapshot, &graph, &screen, &radius, &ends, self.color());
        snapshot.pop();
        true
    }

    /// The names placed for each lit node of `ends`, drawn at its share, so they crossfade with
    /// the pictures: a name placed for both at both shares together. Each sits right of its disc
    /// on a soft backdrop of the canvas's colour, which reads over the discs and links under it,
    /// and is dimmed outside the lit node's neighbourhood, its backdrop with it.
    fn paint_labels(
        &self,
        snapshot: &gtk::Snapshot,
        graph: &Graph,
        screen: &[[f64; 2]],
        radius: &dyn Fn(usize) -> f64,
        ends: &[(Option<Light>, f64)],
        ink: gdk::RGBA,
    ) {
        let imp = self.imp();
        let frame = imp.frame.get() + 1;
        imp.frame.set(frame);
        // Each name drawn with its alpha, and where it is in that list.
        let mut names: Vec<(usize, pango::Layout, f32)> = Vec::new();
        let mut slot: HashMap<usize, usize> = HashMap::new();
        for &(light, share) in ends {
            let lit = light.map(|l| l.node);
            let near: HashSet<usize> = lit
                .map(|l| graph.adjacency[l].iter().copied().chain([l]).collect())
                .unwrap_or_default();
            let placed = self.place(graph, self.camera(), screen, radius, light, false);
            for (i, layout) in placed {
                let dim = light.filter(|_| !near.contains(&i)).map(|l| l.dim);
                let alpha = match (dim, graph.nodes[i].kind) {
                    (Some(dim), _) => dim,
                    (None, kind) if model::paint_of(kind) == Paint::Ghost => {
                        theme::GRAPH_FAINT_ALPHA
                    }
                    (None, _) => ink.alpha(),
                } * share as f32;
                match slot.entry(i) {
                    Entry::Occupied(at) => names[*at.get()].2 += alpha,
                    Entry::Vacant(at) => {
                        at.insert(names.len());
                        names.push((i, layout, alpha));
                    }
                }
            }
        }
        let shown = names.iter().map(|(i, ..)| graph.nodes[*i].key.clone());
        imp.shown.replace(shown.collect());
        // The backdrops first, so none covers a name: a rounded colour each, which took GL on
        // llvmpipe 10 ms a frame round the note where one filled path of them all took 14.
        let page = crate::highlight::page(adw::StyleManager::default().is_dark());
        let [x, y] = BACKDROP_PAD;
        let mut texts = Vec::with_capacity(names.len());
        for (i, layout, alpha) in names {
            let (width, height) = layout.pixel_size();
            let at = graphene::Point::new(
                (screen[i][0] + radius(i) + NAME_GAP) as f32,
                (screen[i][1] - f64::from(height) / 2.0) as f32,
            );
            let room = graphene::Rect::new(
                at.x() - x,
                at.y() - y,
                width as f32 + 2.0 * x,
                height as f32 + 2.0 * y,
            );
            snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(room, BACKDROP_RADIUS));
            snapshot.append_color(&theme::at(page, theme::GRAPH_BACKDROP_ALPHA * alpha), &room);
            snapshot.pop();
            texts.push((layout, at, alpha));
        }
        for (layout, at, alpha) in texts {
            snapshot.save();
            snapshot.translate(&at);
            snapshot.append_layout(&layout, &theme::at(ink, alpha));
            snapshot.restore();
        }
        // A whole vault panned across lays out every name in turn: past a few frames' worth only
        // the names drawn in this one are kept.
        let mut labels = imp.labels.borrow_mut();
        if labels.len() > LABELS_KEPT {
            labels.retain(|_, label| label.drawn == frame);
        }
    }

    /// The names that go on the canvas with `light`, best first, each laid out: the file in
    /// front, the node the keyboard is on and the lit node always, then the names drawn in the
    /// last frame, so they stay while the nodes move, the lit node's neighbours and the rest,
    /// best-linked first, each where its box meets none placed before, [`LABELS_MAX`] in all
    /// (user decisions 2026-11-22). The pointer's light, which dims the most, puts its node's
    /// neighbours before the last frame's names, so they show at once. A name's box is guessed
    /// before it is laid out, so one that does not fit costs no layout. `screen` and `radius` are
    /// at `camera`. The names at `rest` leave out the file in front, the node the keyboard is on
    /// and the last frame's, so they follow only the graph and the canvas.
    fn place(
        &self,
        graph: &Graph,
        camera: Camera,
        screen: &[[f64; 2]],
        radius: &dyn Fn(usize) -> f64,
        light: Option<Light>,
        rest: bool,
    ) -> Vec<(usize, pango::Layout)> {
        let imp = self.imp();
        let lit = light.map(|l| l.node);
        let index = |key: &RefCell<Option<String>>| {
            (key.borrow().as_deref()).and_then(|k| graph.index_of(k))
        };
        let [front, current] = [&imp.front, &imp.current].map(|key| index(key).filter(|_| !rest));
        let always = [front, current, lit];
        let mut near = lit.map_or_else(Vec::new, |l| graph.adjacency[l].clone());
        near.sort_by_key(|&j| std::cmp::Reverse(graph.adjacency[j].len()));
        let by_degree = self.by_degree(graph);
        let [char_width, line] = self.metrics();
        let frame = imp.frame.get();
        let mut labels = imp.labels.borrow_mut();
        let mut taken = camera::Occupied::new(self.size(), camera.offset);
        let mut placed: Vec<(usize, pango::Layout)> = Vec::new();
        let shown: Vec<usize> = match rest {
            true => Vec::new(),
            false => (imp.shown.borrow().iter())
                .filter_map(|key| graph.index_of(key))
                .collect(),
        };
        let (first, then) = match light.is_some_and(|l| l.dim == theme::GRAPH_DIM_ALPHA) {
            true => (near, shown),
            false => (shown, near),
        };
        let candidates = always.into_iter().flatten().chain(first).chain(then);
        for i in candidates.chain(by_degree.iter().copied()) {
            if placed.len() == LABELS_MAX {
                break;
            }
            if !self.visible(i) {
                continue;
            }
            let must = always.contains(&Some(i));
            if must && placed.iter().any(|&(j, _)| j == i) {
                continue;
            }
            let room = |[width, height]: [f64; 2]| {
                let (x, y) = (
                    screen[i][0] + radius(i) + NAME_GAP,
                    screen[i][1] - height / 2.0,
                );
                [x, y, x + width, y + height]
            };
            let fits = |b: [f64; 4]| match must {
                true => taken.shows(b),
                false => taken.fits(b),
            };
            let node = &graph.nodes[i];
            let name = model::label(node);
            let guess = name.chars().count() as f64 * char_width;
            if !fits(room([guess.min(f64::from(LABEL_WIDTH)), line])) {
                continue;
            }
            if !labels.contains_key(&node.key) {
                let layout = self.create_pango_layout(Some(name));
                layout.set_width(LABEL_WIDTH * pango::SCALE);
                layout.set_ellipsize(pango::EllipsizeMode::End);
                labels.insert(node.key.clone(), Label { layout, drawn: 0 });
            }
            let Some(label) = labels.get_mut(&node.key) else {
                continue;
            };
            let (width, height) = label.layout.pixel_size();
            let b = room([f64::from(width), f64::from(height)]);
            if !fits(b) {
                continue;
            }
            label.drawn = frame;
            taken.take(b);
            placed.push((i, label.layout.clone()));
        }
        placed
    }

    /// The nodes best-linked first, the lower index first where two have as many links, sorted
    /// once a generation.
    fn by_degree(&self, graph: &Graph) -> std::cell::Ref<'_, Vec<usize>> {
        let imp = self.imp();
        let generation = imp.generation.get();
        let stale = {
            let (of, order) = &*imp.by_degree.borrow();
            *of != generation || order.len() != graph.nodes.len()
        };
        if stale {
            let mut order: Vec<usize> = (0..graph.nodes.len()).collect();
            order.sort_by_key(|&i| std::cmp::Reverse(graph.adjacency[i].len()));
            imp.by_degree.replace((generation, order));
        }
        std::cell::Ref::map(imp.by_degree.borrow(), |(_, order)| order)
    }

    /// A character's width and a line's height in the names' font, in pixels, which guess a
    /// name's box before it is laid out.
    fn metrics(&self) -> [f64; 2] {
        if let Some(metrics) = self.imp().metrics.get() {
            return metrics;
        }
        let font = self.pango_context().metrics(None, None);
        let metrics = [
            font.approximate_char_width(),
            font.ascent() + font.descent(),
        ]
        .map(|v| f64::from(v) / f64::from(pango::SCALE));
        self.imp().metrics.set(Some(metrics));
        metrics
    }
}

/// `colour` as the drawer takes it.
fn rgba(colour: gdk::RGBA) -> Rgba {
    [colour.red(), colour.green(), colour.blue(), colour.alpha()]
}

#[cfg(feature = "bench")]
impl GraphView {
    /// A key pressed over the canvas, as the keyboard lands one: the arrows and Enter.
    pub fn press_key(&self, key: gdk::Key) {
        self.grab_focus();
        self.key(
            &gtk::EventControllerKey::new(),
            key,
            gdk::ModifierType::empty(),
        );
    }

    /// A press on node `i`, as a click lands one.
    pub fn press(&self, i: usize, keep: bool) {
        self.grab_focus();
        if let Some(open) = self.imp().open.borrow().clone() {
            open(i, keep);
        }
    }

    pub fn settled(&self) -> bool {
        self.imp().settled.get()
    }

    /// The layout's frames landed since the last change.
    pub fn frames(&self) -> usize {
        self.imp().frames.get()
    }

    /// When a picture of what is shown was first on screen.
    pub fn shown_at(&self) -> Option<std::time::Instant> {
        self.imp().shown_at.get()
    }

    /// How long each frame drawn since the last call took, in ms.
    pub fn take_paints(&self) -> Vec<f64> {
        self.imp().painted.take()
    }

    /// How long the worker took to draw each picture shown since the last call, in ms.
    pub fn take_draws(&self) -> Vec<f64> {
        self.imp().draws.take()
    }

    /// Input `k` of a run, as the pointer gives it: a pan, a zoom in round the middle, or the
    /// pointer over node `k`.
    pub fn bench_input(&self, k: usize) {
        let size = self.size();
        match k % 3 {
            0 => {
                let mut camera = self.camera();
                camera.pan([24.0, 12.0]);
                self.set_camera(camera);
            }
            1 => self.zoom_to(self.camera().zoom * 1.1, [size[0] / 2.0, size[1] / 2.0]),
            _ => {
                let at = self.imp().at.borrow().get(k).copied();
                if let Some(p) = at {
                    let node = self.node_at(self.camera().to_screen(p));
                    self.hover(node);
                }
            }
        }
    }

    /// How many pixels of the picture shown anything covers.
    pub fn inked(&self) -> usize {
        let picture = self.imp().picture.borrow();
        let Some(texture) = picture.as_ref().map(|p| &p.texture) else {
            return 0;
        };
        let (width, height) = (texture.width() as usize, texture.height() as usize);
        let mut data = vec![0; width * height * 4];
        texture.download(&mut data, width * 4);
        data.chunks(4).filter(|px| px[3] > 0).count()
    }

    /// The pointer off every node.
    pub fn bench_unhover(&self) {
        self.hover(None);
    }

    /// Node `k`, wrapping round, made the file in front.
    pub fn bench_front(&self, k: usize) {
        let key = {
            let graph = self.graph();
            let n = graph.nodes.len().max(1);
            graph.nodes.get(k % n).map(|node| node.key.clone())
        };
        self.set_front(key);
    }

    /// The serial of the last view asked of the worker, and of the picture shown.
    pub fn serials(&self) -> (u64, u64) {
        let imp = self.imp();
        let shown = imp.picture.borrow().as_ref().map_or(0, |p| p.serial);
        (imp.serial.get(), shown)
    }

    /// What tells whether the layout's thread has ended once the canvas is gone.
    pub fn worker_life(&self) -> Option<std::sync::Weak<impl Sized + use<>>> {
        self.imp().worker.borrow().as_ref().map(Worker::life)
    }

    pub fn front(&self) -> Option<String> {
        self.imp().front.borrow().clone()
    }

    /// The node the keyboard is on, by key.
    pub fn current(&self) -> Option<String> {
        self.imp().current.borrow().clone()
    }

    /// The node lit, by key.
    pub fn lit(&self) -> Option<String> {
        let i = self.imp().hover.get()?;
        self.graph().nodes.get(i).map(|node| node.key.clone())
    }

    /// Pan so `key`'s node sits at canvas point `at`, as a drag of the background does.
    pub fn put(&self, key: &str, at: [f64; 2]) {
        let i = self.graph().index_of(key);
        let Some(p) = i.and_then(|i| self.imp().at.borrow().get(i).copied()) else {
            return;
        };
        let mut camera = self.camera();
        let s = camera.to_screen(p);
        camera.pan([at[0] - s[0], at[1] - s[1]]);
        self.set_camera(camera);
    }

    /// A wheel notch down, as the wheel lands one.
    pub fn notch(&self) {
        self.ease_pan([0.0, -NOTCH]);
    }

    /// Whether the canvas is easing over, as a wheel notch or the file in front has it.
    pub fn easing(&self) -> bool {
        let wheel = self.imp().wheel.borrow();
        wheel
            .as_ref()
            .is_some_and(|w| w.state() == adw::AnimationState::Playing)
    }

    /// The keys of the nodes shown, sorted.
    pub fn shown_keys(&self) -> Vec<String> {
        let graph = self.graph();
        let shown = (graph.nodes.iter().enumerate()).filter(|&(i, _)| self.visible(i));
        let mut keys: Vec<String> = shown.map(|(_, n)| n.key.clone()).collect();
        keys.sort();
        keys
    }

    /// Where `key`'s node is, in the layout's units.
    pub fn place_of(&self, key: &str) -> Option<[f32; 2]> {
        let i = self.graph().index_of(key)?;
        self.imp().at.borrow().get(i).copied()
    }

    /// Whether the front's node is on the canvas, as [`GraphView::shows`] has it.
    pub fn front_shown(&self) -> bool {
        self.front_at().is_some_and(|p| self.shows(p, self.size()))
    }

    /// The world point in the middle of the canvas, and the zoom.
    pub fn middle(&self) -> ([f32; 2], f64) {
        let (size, camera) = (self.size(), self.camera());
        (camera.to_world(size.map(|side| side / 2.0)), camera.zoom)
    }

    /// Whether the view is what is shown fitted to the canvas as it is now, its names placed
    /// afresh.
    pub fn at_fit(&self) -> bool {
        self.imp().fit.take();
        self.camera() == self.fitted()
    }

    /// Whether the view differs from the fit of the nodes alone, and whether every name the fit
    /// keeps ends on the canvas at the view, unless the view is at half the zoom of the nodes
    /// alone, where names may be cut.
    pub fn names_kept(&self) -> (bool, bool) {
        self.imp().fit.take();
        let names = self.own_fit_names();
        let imp = self.imp();
        let (at, mask, graph) = (imp.at.borrow(), imp.mask.borrow(), imp.graph.borrow());
        let size = self.size();
        let alone = Camera::fit(camera::shown(&at, &mask), size);
        let end = |camera: Camera| {
            let ends = names.iter().map(|&(i, reach)| {
                let r = f64::from(model::radius(graph.adjacency[i].len())) * camera.zoom;
                camera.to_screen(at[i])[0] + r.max(camera::MIN_RADIUS) + reach
            });
            ends.fold(f64::MIN, f64::max)
        };
        let camera = self.camera();
        let floor = camera.zoom <= alone.zoom / 2.0 + 1e-9;
        (camera != alone, end(camera) <= size[0] + 1e-6 || floor)
    }
}

impl Default for GraphView {
    fn default() -> Self {
        GraphView::new()
    }
}

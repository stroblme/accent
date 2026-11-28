//! The graph's two threads (user decision 2026-11-21). The layout's thread holds the force
//! layout ([`Force`]) and takes the canvas's changes and drags in the order they were made,
//! between its steps. While the layout moves it steps it on a clock of its own, [`STEP`] apart,
//! and hands each state to the drawing thread, the newest replacing one not drawn yet. The
//! drawing thread draws the links and nodes ([`raster`]) for the newest places and the newest
//! view the canvas asked for, once the canvas has taken the last frame, and leaves the places
//! and that picture in a slot. A picture of the places, links and camera the last one was drawn
//! for, which lights, rings or accents other nodes, draws over the last one's links
//! ([`raster::Links`]) rather than every link again. A change shows at once, its new nodes where they were placed,
//! before the layout has taken a step, and a layout started from nothing shows its nodes before
//! its links (user decision 2026-11-21). So a long draw neither slows the layout down nor holds
//! the main loop, and a slow frame drops places rather than falling behind. With animations off
//! the layout settles in one go, and a fitting view's places so settled go to the canvas before
//! they are drawn, so it works out the names their fit keeps for them rather than for the places
//! before. Both threads end when the canvas drops its [`Worker`].

#[cfg(any(test, feature = "bench"))]
use std::sync::Weak;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use accent_core::graph::layout::{Layout as Force, Spread};
use gtk::{gdk, glib};

use super::camera::{self, Camera};
use super::model::{self, Paint};
use super::raster::{self, Scene, View};

/// The most steps a settle takes, which a cold layout of any size settles well within (300).
const MAX_SETTLE: usize = 1000;

/// How long a step of the moving layout takes at least: a frame at 60 Hz, so it moves at the
/// speed it was tuned at whatever the canvas paints.
const STEP: Duration = Duration::from_micros(16_667);

pub enum Cmd {
    /// A change of what the canvas shows, generation `generation`: the nodes `removed` taken out
    /// in this order as `Vec::swap_remove` does, then those `added` appended, each beside the
    /// node it names, then every link, by the indices after the change, with the ends its arrow's
    /// heads point at (`Graph::heads`), each node's paint and whether it is shown, which a node
    /// the find bar's query hides is not. With `animate` the layout moves on its clock, else it
    /// settles at once.
    Change {
        generation: u64,
        removed: Vec<usize>,
        added: Vec<Option<usize>>,
        links: Vec<(usize, usize)>,
        heads: Vec<u8>,
        paints: Vec<Paint>,
        shown: Vec<bool>,
        animate: bool,
    },
    /// Node `i` held at a place, as a drag holds it.
    Pin(usize, [f32; 2]),
    Unpin(usize),
    /// Settle at once and hand the places over once: a drag let go with animations off.
    Settle,
    /// The nodes spread anew, moving there as the layout steps, or at once without animations.
    Spread(Spread),
}

/// The places the layout reached, for the generation of the canvas's graph they are of, and
/// the graph drawn there.
pub struct Frame {
    pub generation: u64,
    pub at: Vec<[f32; 2]>,
    pub settled: bool,
    /// None until the canvas has said how it wants the graph drawn.
    pub picture: Option<Picture>,
    /// Places settled in one go, not drawn yet nor settled: the canvas works out the names a fit
    /// keeps for them, then says so ([`Worker::named`]), and they are drawn after.
    pub naming: bool,
    /// Whether the places moved since the last frame, for the drill.
    #[cfg(any(test, feature = "bench"))]
    pub moved: bool,
}

/// The graph drawn for a view: at the camera it was drawn at, which is the fitted one while the
/// view fits, on a canvas of `size`.
pub struct Picture {
    pub texture: gdk::MemoryTexture,
    pub camera: Camera,
    pub size: [f64; 2],
    /// The view's serial, and what it lit.
    pub serial: u64,
    pub lit: Option<raster::Light>,
    /// How long it took to draw, in ms, and the generation drawn, for the drill.
    #[cfg(feature = "bench")]
    pub ms: f64,
    #[cfg(feature = "bench")]
    pub generation: u64,
}

pub struct Worker {
    tx: Sender<Cmd>,
    shared: Arc<Shared>,
}

/// What the two threads and the canvas share.
#[derive(Default)]
struct Shared {
    /// The newest frame drawn, for the canvas to take.
    slot: Mutex<Option<Frame>>,
    draw: Mutex<Draw>,
    /// Wakes the drawing thread when there is something to draw or the canvas took a frame.
    wake: Condvar,
}

/// What the drawing thread draws next.
struct Draw {
    places: Option<Places>,
    view: Option<(u64, View)>,
    /// Whether the places or the view changed since the last frame was drawn.
    dirty: bool,
    /// Whether the canvas took the last frame, so the next may be drawn.
    taken: bool,
    /// Whether the canvas is working out the names for the places last handed to it.
    naming: bool,
    /// Whether the layout's thread has ended.
    done: bool,
}

impl Default for Draw {
    fn default() -> Self {
        Draw {
            places: None,
            view: None,
            dirty: false,
            taken: true,
            naming: false,
            done: false,
        }
    }
}

/// A state of the layout, and what it is drawn with.
struct Places {
    generation: u64,
    at: Arc<Vec<[f32; 2]>>,
    settled: bool,
    /// Whether a drag holds a node, which a fitting view is not fitted round.
    held: bool,
    shape: Arc<Shape>,
    /// A layout started from nothing whose nodes are not drawn yet: they are, before its links.
    cold: bool,
    /// Settled in one go, so the canvas has seen none of the places on the way: a fitting view
    /// has them named before they are drawn.
    at_once: bool,
    #[cfg(any(test, feature = "bench"))]
    moved: bool,
}

/// What a generation's places are drawn with: its links and their arrows' heads, its nodes'
/// paints, their neighbours, and which of them are shown.
struct Shape {
    links: Vec<(usize, usize)>,
    heads: Vec<u8>,
    paints: Vec<Paint>,
    near: Vec<Vec<usize>>,
    shown: Vec<bool>,
}

impl Worker {
    /// The threads, the layout spread as `spread` says.
    pub fn start(spread: Spread) -> Worker {
        let (tx, rx) = mpsc::channel();
        let shared = Arc::new(Shared::default());
        let (layout, drawing) = (shared.clone(), shared.clone());
        std::thread::Builder::new()
            .name("accent-graph".into())
            .spawn(move || {
                lay_out(&rx, &layout, spread);
                lock(&layout.draw).done = true;
                layout.wake.notify_all();
            })
            .expect("spawn the graph's layout thread");
        std::thread::Builder::new()
            .name("accent-graph-draw".into())
            .spawn(move || draw(&drawing))
            .expect("spawn the graph's drawing thread");
        Worker { tx, shared }
    }

    pub fn send(&self, cmd: Cmd) {
        // The layout's thread only ends once this side drops its sender.
        let _ = self.tx.send(cmd);
    }

    /// Draw the graph as `view` asks from now on, `serial` naming it.
    pub fn view(&self, serial: u64, view: View) {
        let mut draw = lock(&self.shared.draw);
        draw.view = Some((serial, view));
        draw.dirty = true;
        self.shared.wake.notify_all();
    }

    /// The canvas has worked out the names for the places of a frame handed to it for that, which
    /// are drawn now.
    pub fn named(&self) {
        lock(&self.shared.draw).naming = false;
        self.shared.wake.notify_all();
    }

    /// The latest frame drawn, once; the next is drawn once this one is taken.
    pub fn take(&self) -> Option<Frame> {
        let frame = lock(&self.shared.slot).take();
        if frame.is_some() {
            lock(&self.shared.draw).taken = true;
            self.shared.wake.notify_all();
        }
        frame
    }

    /// What tells whether the threads have ended once this side is gone: what they share.
    #[cfg(any(test, feature = "bench"))]
    pub fn life(&self) -> Weak<impl Sized + use<>> {
        Arc::downgrade(&self.shared)
    }
}

/// `mutex` locked, whether or not a thread panicked holding it: what it holds is replaced
/// whole, never left half-written.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The layout's thread, until the canvas drops its sender.
fn lay_out(rx: &Receiver<Cmd>, shared: &Shared, spread: Spread) {
    let mut force = Force::new();
    force.set_spread(spread);
    let mut shape = Arc::new(Shape {
        links: Vec::new(),
        heads: Vec::new(),
        paints: Vec::new(),
        near: Vec::new(),
        shown: Vec::new(),
    });
    let (mut generation, mut animate) = (0, true);
    let mut held = None::<(usize, [f32; 2])>;
    // What a layout started from nothing is to show, which it takes once it has first settled
    // round every node, so a node hidden from the start is not left on d3's first spiral, where
    // it would come back from once shown. A change meanwhile updates it.
    let mut pending = None::<Vec<bool>>;
    // The places, the node a drag holds at its pin, handed to the drawing thread.
    let hand = |force: &Force,
                generation,
                shape: &Arc<Shape>,
                held: Option<(usize, [f32; 2])>,
                [cold, at_once]: [bool; 2]| {
        let mut at = force.positions().to_vec();
        if let Some((i, p)) = held.filter(|&(i, _)| i < at.len()) {
            at[i] = p;
        }
        let mut draw = lock(&shared.draw);
        let undrawn = draw
            .places
            .take()
            .filter(|p| p.cold && p.generation == generation);
        draw.places = Some(Places {
            generation,
            at: Arc::new(at),
            settled: force.settled(),
            held: held.is_some(),
            shape: shape.clone(),
            cold: cold || undrawn.is_some(),
            at_once,
            #[cfg(any(test, feature = "bench"))]
            moved: true,
        });
        draw.dirty = true;
        shared.wake.notify_all();
    };
    loop {
        // An empty layout, before the first change, has nothing to move.
        let moving = animate && !force.settled() && !force.positions().is_empty();
        // Moving, it takes what came meanwhile and steps on; still, it waits for the next.
        let mut cmds = Vec::new();
        if !moving {
            match rx.recv() {
                Ok(cmd) => cmds.push(cmd),
                Err(_) => return,
            }
        }
        loop {
            match rx.try_recv() {
                Ok(cmd) => cmds.push(cmd),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }
        let (mut settle, mut changed, mut cold) = (false, false, false);
        for cmd in cmds {
            let len = force.positions().len();
            match cmd {
                Cmd::Change {
                    generation: g,
                    removed,
                    added,
                    links,
                    heads,
                    paints,
                    shown,
                    animate: a,
                } => {
                    cold |= len == 0;
                    for i in removed {
                        force.remove(i);
                        // The node a drag holds moves as the layout's own does.
                        let last = force.positions().len();
                        held = (held.filter(|&(h, _)| h != i))
                            .map(|(h, at)| (if h == last { i } else { h }, at));
                    }
                    for near in added {
                        force.add(near);
                    }
                    force.set_links(&links);
                    match cold || pending.is_some() {
                        true => pending = Some(shown.clone()),
                        false => force.set_shown(&shown),
                    }
                    let mut near = vec![Vec::new(); force.positions().len()];
                    for &(a, b) in &links {
                        near[a].push(b);
                        near[b].push(a);
                    }
                    shape = Arc::new(Shape {
                        links,
                        heads,
                        paints,
                        near,
                        shown,
                    });
                    (generation, animate) = (g, a);
                    settle |= !a;
                    changed = true;
                }
                Cmd::Pin(i, at) if i < len => {
                    force.pin(i, at);
                    held = Some((i, at));
                    changed = true;
                }
                // Handed over too, so a canvas waiting on a layout that settled under the
                // drag gets a frame and stops.
                Cmd::Unpin(i) if i < len => {
                    force.unpin(i);
                    held = None;
                    changed = true;
                }
                Cmd::Pin(..) | Cmd::Unpin(_) => {}
                Cmd::Settle => settle = true,
                Cmd::Spread(spread) => {
                    force.set_spread(spread);
                    settle |= !animate;
                }
            }
        }
        // A change shows where its nodes were placed, before a step.
        if changed {
            hand(&force, generation, &shape, held, [cold, false]);
        }
        let t = Instant::now();
        let moving = animate && !force.settled() && !force.positions().is_empty();
        match (settle, moving) {
            (true, _) => {
                settle_all(&mut force);
                if unmask(&mut force, &mut pending) {
                    settle_all(&mut force);
                }
                hand(&force, generation, &shape, held, [false, true]);
            }
            (false, true) => {
                force.step();
                unmask(&mut force, &mut pending);
                hand(&force, generation, &shape, held, [false; 2]);
                std::thread::sleep(STEP.saturating_sub(t.elapsed()));
            }
            (false, false) => {}
        }
    }
}

/// Step `force` until it settles, at most [`MAX_SETTLE`] steps.
fn settle_all(force: &mut Force) {
    for _ in 0..MAX_SETTLE {
        if force.step() == 0.0 {
            break;
        }
    }
}

/// Once `force` has settled, have it take the mask `pending` kept for it: whether that set it
/// moving again.
fn unmask(force: &mut Force, pending: &mut Option<Vec<bool>>) -> bool {
    match pending.take_if(|_| force.settled()) {
        Some(shown) => {
            force.set_shown(&shown);
            !force.settled()
        }
        None => false,
    }
}

/// What the last picture's links were drawn for: its places and links, the camera, the canvas,
/// whether they had arrows and whether they were left out. A picture of the same draws over
/// their coverage.
struct Drawn {
    at: Arc<Vec<[f32; 2]>>,
    shape: Arc<Shape>,
    camera: Camera,
    size: [f64; 2],
    scale: f64,
    arrows: bool,
    bare: bool,
}

impl Drawn {
    fn same(&self, other: &Drawn) -> bool {
        let plain = |d: &Drawn| (d.camera, d.size, d.scale, d.arrows, d.bare);
        Arc::ptr_eq(&self.at, &other.at)
            && Arc::ptr_eq(&self.shape, &other.shape)
            && plain(self) == plain(other)
    }
}

/// The drawing thread, until the layout's thread has ended.
fn draw(shared: &Shared) {
    // The camera last drawn at, which a fitting view keeps while a drag holds a node.
    let mut fitted = Camera::default();
    // The last picture's links, and what they were drawn for.
    let mut links = raster::Links::default();
    let mut drawn = None::<Drawn>;
    loop {
        let (places, view, bare) = {
            let mut draw = lock(&shared.draw);
            while !draw.done && !(draw.dirty && draw.taken && !draw.naming && draw.places.is_some())
            {
                draw = shared.wake.wait(draw).unwrap_or_else(|p| p.into_inner());
            }
            let draw = &mut *draw;
            let Some(p) = draw.places.as_mut().filter(|_| !draw.done) else {
                return;
            };
            (draw.dirty, draw.taken) = (false, false);
            // Places settled in one go go to a fitting view's canvas first, for the names it fits
            // them with, and are drawn once it has worked those out.
            let fitting = (draw.view.as_ref()).is_some_and(|(_, view)| view.camera.fitting);
            if std::mem::take(&mut p.at_once) && fitting && !p.held {
                (draw.naming, draw.dirty) = (true, true);
                *lock(&shared.slot) = Some(Frame {
                    generation: p.generation,
                    at: p.at.to_vec(),
                    settled: false,
                    picture: None,
                    naming: true,
                    #[cfg(any(test, feature = "bench"))]
                    moved: false,
                });
                continue;
            }
            // A cold layout's nodes first, and its links in the next picture.
            let bare = p.cold && draw.view.is_some();
            if bare {
                p.cold = false;
                draw.dirty = true;
            }
            let places = Places {
                generation: p.generation,
                at: p.at.clone(),
                settled: p.settled,
                held: p.held,
                shape: p.shape.clone(),
                cold: false,
                at_once: false,
                #[cfg(any(test, feature = "bench"))]
                moved: std::mem::take(&mut p.moved),
            };
            (places, draw.view.clone(), bare)
        };
        #[cfg(feature = "bench")]
        let t = Instant::now();
        let picture = view.and_then(|(serial, view)| {
            let shown = camera::shown(&places.at, &places.shape.shown);
            let camera = match (view.camera.fitting, places.held) {
                (true, false) => {
                    let shape = &places.shape;
                    let radius = |i: usize| model::radius(shape.near.get(i).map_or(0, Vec::len));
                    let reaches = camera::reaches(&places.at, &shape.shown, &view.names, radius);
                    Camera::fit_named(shown, reaches, view.size)
                }
                (true, true) => fitted,
                (false, _) => view.camera,
            };
            fitted = camera;
            let scene = Scene {
                at: &places.at,
                paints: &places.shape.paints,
                near: &places.shape.near,
                links: if bare { &[] } else { &places.shape.links },
                heads: &places.shape.heads,
                shown: &places.shape.shown,
            };
            let now = Drawn {
                at: places.at.clone(),
                shape: places.shape.clone(),
                camera,
                size: view.size,
                scale: view.scale,
                arrows: view.arrows,
                bare,
            };
            let still = drawn.as_ref().is_some_and(|d| d.same(&now));
            drawn = Some(now);
            let px = raster::draw(&scene, &view, camera, &mut links, [still, places.settled]);
            picture(px, &view, camera, serial)
        });
        #[cfg(feature = "bench")]
        let picture = picture.map(|p| Picture {
            ms: t.elapsed().as_secs_f64() * 1000.0,
            generation: places.generation,
            ..p
        });
        *lock(&shared.slot) = Some(Frame {
            generation: places.generation,
            at: places.at.to_vec(),
            // Not while its links are still to come, so the canvas waits for them.
            settled: places.settled && !bare,
            picture,
            naming: false,
            #[cfg(any(test, feature = "bench"))]
            moved: places.moved,
        });
    }
}

/// `px`, drawn as `view` asks at `camera`, as a picture; none on a canvas of no pixels.
fn picture(px: Arc<raster::Pixels>, view: &View, camera: Camera, serial: u64) -> Option<Picture> {
    (px.width > 0 && px.height > 0).then(|| Picture {
        texture: gdk::MemoryTexture::new(
            px.width as i32,
            px.height as i32,
            gdk::MemoryFormat::B8g8r8a8Premultiplied,
            &glib::Bytes::from_owned(Kept(px.clone())),
            px.width * 4,
        ),
        camera,
        size: view.size,
        serial,
        lit: view.lit,
        #[cfg(feature = "bench")]
        ms: 0.0,
        #[cfg(feature = "bench")]
        generation: 0,
    })
}

/// A picture's pixels, which the drawing thread keeps for the next picture, as its texture's
/// bytes.
struct Kept(Arc<raster::Pixels>);

impl AsRef<[u8]> for Kept {
    fn as_ref(&self) -> &[u8] {
        &self.0.data
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk::prelude::*;
    use std::time::{Duration, Instant};

    /// The next frame, one handed over to be named included.
    fn next(worker: &Worker) -> Frame {
        let t = Instant::now();
        loop {
            if let Some(frame) = worker.take() {
                return frame;
            }
            assert!(t.elapsed() < Duration::from_secs(10), "no frame");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// The next frame of places to show, one handed over to be named said named at once.
    fn frame(worker: &Worker) -> Frame {
        loop {
            let frame = next(worker);
            if !frame.naming {
                return frame;
            }
            worker.named();
        }
    }

    /// `added` new nodes, `nodes` in all, the first two linked.
    fn change(generation: u64, added: usize, nodes: usize, animate: bool) -> Cmd {
        Cmd::Change {
            generation,
            removed: Vec::new(),
            added: vec![None; added],
            links: vec![(0, 1)],
            heads: vec![2],
            paints: vec![Paint::Ink; nodes],
            shown: vec![true; nodes],
            animate,
        }
    }

    fn view() -> View {
        View {
            camera: Camera::default(),
            names: Vec::new(),
            size: [40.0, 30.0],
            scale: 2.0,
            lit: None,
            front: Some(0),
            current: None,
            arrows: false,
            colours: raster::Colours {
                ink: [0.0, 0.0, 0.0, 1.0],
                lanes: [[1.0; 4]; 5],
                accent: [0.0, 0.0, 1.0, 1.0],
            },
        }
    }

    /// A change shows at once where its nodes were placed, a moving layout hands over places
    /// on its own, drawn once there is a view, one without animations hands its settled places
    /// over to be named and ends on one settled frame drawn with the view asked for them, and
    /// the threads end with the sender.
    #[test]
    fn the_thread_steps_draws_settles_and_ends() {
        let worker = Worker::start(Spread::default());
        worker.send(change(1, 3, 3, true));
        let first = frame(&worker);
        assert_eq!((first.generation, first.at.len()), (1, 3));
        assert!(!first.settled && first.moved && first.picture.is_none());
        worker.view(7, view());
        let drawn = loop {
            if let Some(picture) = frame(&worker).picture {
                break picture;
            }
        };
        assert_eq!(drawn.serial, 7);
        assert_eq!((drawn.texture.width(), drawn.texture.height()), (80, 60));
        // A change without animations, while the layout still moves.
        worker.send(change(2, 1, 4, false));
        let named = loop {
            let f = next(&worker);
            if f.naming {
                break f;
            }
        };
        assert!(named.generation == 2 && !named.settled && named.picture.is_none());
        worker.view(8, view());
        worker.named();
        let settled = frame(&worker);
        assert!(settled.generation == 2 && settled.settled);
        assert!(settled.at == named.at && settled.moved);
        let drawn = settled.picture.expect("a picture of the settled layout");
        assert_eq!(drawn.serial, 8);
        std::thread::sleep(Duration::from_millis(50));
        assert!(worker.take().is_none(), "one frame a settle");
        // A new spread, animations still off, settles at once with the nodes further apart.
        worker.send(Cmd::Spread(Spread(2.0)));
        let spread = frame(&worker);
        let apart = |at: &[[f32; 2]]| (at[0][0] - at[1][0]).hypot(at[0][1] - at[1][1]);
        assert!(spread.settled && apart(&spread.at) > 1.5 * apart(&settled.at));
        let life = worker.life();
        drop(worker);
        let t = Instant::now();
        while life.upgrade().is_some() {
            assert!(t.elapsed() < Duration::from_secs(10), "the thread runs on");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// A layout started from nothing with a node hidden settles round every node first, so the
    /// hidden one leaves d3's first spiral as the rest do, and then hides it. A node hidden later
    /// keeps its place, and with every node hidden the layout settles at once.
    #[test]
    fn a_cold_layout_hides_its_nodes_once_settled_round_all_of_them() {
        let change = |generation, added, shown: [bool; 3]| Cmd::Change {
            generation,
            removed: Vec::new(),
            added: vec![None; added],
            links: vec![(0, 1), (1, 2)],
            heads: vec![2, 2],
            paints: vec![Paint::Ink; 3],
            shown: shown.to_vec(),
            animate: false,
        };
        let settled = |worker: &Worker, generation| loop {
            let f = frame(worker);
            if f.generation == generation && f.settled {
                break f;
            }
        };
        let mut spiral = Force::new();
        for _ in 0..3 {
            spiral.add(None);
        }
        let worker = Worker::start(Spread::default());
        worker.send(change(1, 3, [true, true, false]));
        let first = settled(&worker, 1);
        assert_ne!(first.at[2], spiral.positions()[2]);
        worker.send(change(2, 0, [true, false, true]));
        let second = settled(&worker, 2);
        assert_eq!(second.at[1], first.at[1]);
        assert_ne!(second.at[2], first.at[2]);
        worker.send(change(3, 0, [false; 3]));
        assert_eq!(settled(&worker, 3).at, second.at);
    }

    /// A cold layout settled at once shows its nodes, then a settled frame with its links.
    #[test]
    fn a_cold_layout_settled_at_once_gets_its_links() {
        let worker = Worker::start(Spread::default());
        let view = View {
            size: [400.0, 300.0],
            ..view()
        };
        worker.view(1, view.clone());
        worker.send(change(1, 2, 2, false));
        let settled = loop {
            let f = frame(&worker);
            if f.settled {
                break f;
            }
        };
        let picture = settled.picture.expect("a picture");
        let (w, h) = (picture.texture.width(), picture.texture.height());
        let mut pixels = vec![0; (w * h * 4) as usize];
        picture.texture.download(&mut pixels, (w * 4) as usize);
        let [a, b] = [0, 1].map(|i| picture.camera.to_screen(settled.at[i]));
        let mid = [
            (a[0] + b[0]) * view.scale / 2.0,
            (a[1] + b[1]) * view.scale / 2.0,
        ];
        let alpha = pixels[(mid[1] as usize * w as usize + mid[0] as usize) * 4 + 3];
        assert!(alpha > 0, "the link between the two nodes is drawn");
    }
}

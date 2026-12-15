//! A walk reading many diagrams stays near its allowance however much reading one of them holds.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

/// The system allocator, counting what it holds now and the most it held.
struct Counting;

static HELD: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let held = HELD.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
        PEAK.fetch_max(held, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        HELD.fetch_sub(layout.size(), Ordering::Relaxed);
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

/// The most held while `f` runs, past what was held before it.
fn peak(f: impl FnOnce()) -> usize {
    let before = HELD.load(Ordering::Relaxed);
    PEAK.store(before, Ordering::Relaxed);
    f();
    PEAK.load(Ordering::Relaxed) - before
}

/// Diagrams of empty cells, each 1 MiB, which a reader holds 27 times over as cells: the shape of
/// a hostile file far below its budget. Read side by side, these twenty held 353 MiB on 20
/// threads (2026-12-15).
#[test]
fn diagrams_past_a_share_of_the_allowance_are_read_one_at_a_time() {
    let mut xml = String::from(r#"<mxfile><diagram id="p" name="P"><mxGraphModel><root>"#);
    for i in 0.. {
        if xml.len() > 1 << 20 {
            break;
        }
        xml.push_str(&format!(r#"<mxCell id="c{i}" value="x"/>"#));
    }
    xml.push_str("</root></mxGraphModel></diagram></mxfile>");
    let one = peak(|| drop(accent_drawio::File::from_bytes(xml.as_bytes()).unwrap()));
    let vault = tempfile::tempdir().unwrap();
    for k in 0..20 {
        std::fs::write(vault.path().join(format!("d{k}.drawio")), &xml).unwrap();
    }
    let db = tempfile::tempdir().unwrap();
    let mut index = accent_core::index::Index::open(&db.path().join("index.db")).unwrap();
    let walk = peak(|| drop(index.reconcile(vault.path(), |_| {}).unwrap()));
    // The walk's allowance of file text, one diagram's cells and room for the rest.
    let allowance = 4 * accent_core::fs::MAX_TEXT as usize;
    println!("one {} MiB, walk {} MiB", one >> 20, walk >> 20);
    assert!(walk < allowance + 2 * one, "{} MiB", walk >> 20);
}

//! Render note diagram embeds (`![[x.drawio]]`, `![[x.drawio#Page]]`) as SVG drawing
//! bounds in file colours, which the preview recolours through `look::show_diagram` and an
//! export writes into the page.
//!
//! Read on a worker and draw on the GTK main thread in slices (`work::Slices`). Cache by file
//! version and page, until a picture the diagram names by a path changes or the embeds drawn
//! since weigh two generations ([`Drawn`]), so note renders, theme changes and repeated embeds
//! avoid redundant drawing.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use accent_drawio::File;

use super::files::Files;
use super::render::{self, Area, Pictures};
use crate::look::{self, Stamp};

/// An embed: the file on this machine, the page asked for, and whether its pictures on the web
/// are drawn.
type Embed = (PathBuf, Option<String>, bool);

/// An embed's drawing: the version of the file it was drawn from, and its SVG.
type Drawing = (Stamp, Rc<str>);

thread_local! {
    static DRAWN: RefCell<Drawn> = RefCell::default();
}

/// What the embeds drawn or asked for lately may weigh before the ones asked for before them are
/// let go of: some hundreds of an ordinary diagram's SVG of 20 to 50 kB, or a few holding photos.
const GENERATION: usize = 32 << 20;

/// The embeds drawn, in two generations by weight as `math.rs` keeps formulas: the newer takes
/// each embed drawn or asked for again, and once it weighs [`GENERATION`] it becomes the older,
/// the older let go of. So reading through many notes no longer keeps every drawing they showed,
/// a closed note's and a renamed diagram's among them. Where each embed found the pictures it
/// names by a path is kept apart, a few hundred bytes, so a picture changing still draws an embed
/// whose drawing was let go of again ([`forget`]).
#[derive(Default)]
struct Drawn {
    new: HashMap<Embed, Drawing>,
    old: HashMap<Embed, Drawing>,
    /// What `new` weighs.
    bytes: usize,
    files: HashMap<Embed, Files>,
}

impl Drawn {
    /// The SVG of `key` drawn from the file at `stamp`.
    fn get(&mut self, key: &Embed, stamp: Stamp) -> Option<Rc<str>> {
        let (at, svg) = match self.new.get(key) {
            Some(drawn) => drawn.clone(),
            None => {
                let (key, drawn) = self.old.remove_entry(key)?;
                self.insert(key, drawn.clone());
                drawn
            }
        };
        (at == stamp).then_some(svg)
    }

    fn insert(&mut self, key: Embed, drawn: Drawing) {
        let entry = weight(&key, "");
        self.bytes += entry + drawn.1.len();
        // A drawing of an older version of the file.
        if let Some((_, was)) = self.new.insert(key, drawn) {
            self.bytes -= entry + was.len();
        }
        if self.bytes > GENERATION {
            self.old = std::mem::take(&mut self.new);
            self.bytes = 0;
        }
    }
}

/// About the bytes a kept drawing takes: its entry, its key's path and page, and its SVG.
fn weight((path, page, _): &Embed, svg: &str) -> usize {
    let key = path.as_os_str().len() + page.as_ref().map_or(0, String::len);
    size_of::<(Embed, Drawing)>() + key + svg.len()
}

/// The diagram at `path` as an SVG of its page called `page`, its first without one; `None` for
/// a file that is no diagram or has no such page. Where `web` (the reader said Load for the
/// diagram), its pictures on the web are downloaded first if they are not yet, and drawn, and
/// those it names by a path are read through `files`.
pub async fn svg(
    path: &Path,
    page: Option<&str>,
    web: bool,
    files: Option<Files>,
) -> Option<Rc<str>> {
    let stamp = look::stamp(path)?;
    let key = (path.to_path_buf(), page.map(str::to_string), web);
    let kept = DRAWN.with_borrow_mut(|drawn| drawn.get(&key, stamp));
    if kept.is_some() {
        return kept;
    }
    let (file, i) = read(path, page, web, files.as_ref()).await?;
    let pictures = Pictures {
        web,
        files: files.as_ref(),
    };
    let slices = crate::work::Slices::new();
    let bytes = render::svg(&file, i, Area::Drawing, pictures, &slices)
        .await
        .ok()?;
    let svg: Rc<str> = String::from_utf8(bytes).ok()?.into();
    DRAWN.with_borrow_mut(|drawn| {
        if let Some(files) = files {
            drawn.files.insert(key.clone(), files);
        }
        drawn.insert(key, (stamp, svg.clone()));
    });
    Some(svg)
}

/// The page of the diagram at `path` that [`svg`] draws, painted for paper as vectors, as a
/// note's PDF takes it (`export::paper`); never kept.
pub async fn drawn(
    path: &Path,
    page: Option<&str>,
    web: bool,
    files: Option<Files>,
) -> Option<render::Drawn> {
    let (file, i) = read(path, page, web, files.as_ref()).await?;
    let pictures = Pictures {
        web,
        files: files.as_ref(),
    };
    let slices = crate::work::Slices::new();
    let out = render::Out::Pdf;
    render::draw(&file, i, Area::Drawing, pictures, out, &slices)
        .await
        .ok()
}

/// The diagram at `path` read on a worker and the index of its page called `page`, its first
/// without one, its pictures on the web fetched where `web` and those it names by a path through
/// `files`.
async fn read(
    path: &Path,
    page: Option<&str>,
    web: bool,
    files: Option<&Files>,
) -> Option<(File, usize)> {
    let read = path.to_path_buf();
    let file = crate::work::off_thread("diagram embed", move || {
        File::from_bytes(&std::fs::read(read).ok()?).ok()
    })
    .await??;
    let i = match page {
        Some(name) => super::page_named(&file, name)?,
        None => 0,
    };
    if web {
        super::web::fetch(&super::web::urls(&file)).await;
    }
    if let Some(files) = files {
        files.fetch(&file).await;
    }
    Some((file, i))
}

/// Let go of every embed drawn with a picture the file `rel` may be now that it changed, came
/// (`added`) or went (`Files::naming`): the keys of their diagrams, which the preview draws again.
pub fn forget(rel: &str, added: bool) -> Vec<String> {
    DRAWN.with_borrow_mut(|drawn| {
        let Drawn {
            new,
            old,
            bytes,
            files,
        } = drawn;
        let mut keys = Vec::new();
        files.retain(|embed, files| {
            let named = !files.naming(rel, added).is_empty();
            if named {
                keys.push(files.key().to_string());
                if let Some((_, svg)) = new.remove(embed) {
                    *bytes = bytes.saturating_sub(weight(embed, &svg));
                }
                old.remove(embed);
            }
            !named
        });
        keys
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::SystemTime;

    /// Drawings past two generations let the ones asked for least lately go, one asked for again
    /// stays, and a picture changing still names an embed whose drawing went, so it is drawn
    /// again.
    #[test]
    fn embeds_drawn_long_ago_go_and_a_changed_picture_still_draws_them_again() {
        let vault = tempfile::tempdir().unwrap();
        std::fs::write(vault.path().join("a.png"), b"\x89PNG\r\n\x1a\n").unwrap();
        let root = vault.path().to_path_buf();
        let resolve: Arc<crate::assets::Resolve> =
            Arc::new(move |rel: &str| Some((rel.to_string(), root.join(rel))));
        let files = Files::new(resolve, "d.drawio");
        assert!(files.read("a.png").is_some());
        let stamp = (SystemTime::UNIX_EPOCH, 1);
        let embed = |i: usize| (PathBuf::from(format!("{i}.drawio")), None, false);
        let svg: Rc<str> = "x".repeat(1 << 20).into();
        DRAWN.with_borrow_mut(|drawn| {
            drawn.files.insert(embed(0), files.clone());
            drawn.insert(embed(0), (stamp, svg.clone()));
            drawn.insert(embed(1), (stamp, svg.clone()));
            let mut most = 0;
            for i in 2..200 {
                drawn.insert(embed(i), (stamp, svg.clone()));
                // As a note shown all along draws its embed again.
                assert!(drawn.get(&embed(1), stamp).is_some());
                most = most.max(drawn.new.len() + drawn.old.len());
            }
            assert!(most <= 2 * GENERATION / svg.len() + 2, "{most}");
            // Drawn again and again as its file changes, it weighs one drawing.
            let bytes = drawn.bytes;
            for version in 0..100 {
                drawn.insert(embed(1), ((stamp.0, version), svg.clone()));
            }
            assert_eq!(drawn.bytes, bytes);
            assert!(drawn.get(&embed(0), stamp).is_none());
            assert!(
                drawn.get(&embed(1), (stamp.0, 2)).is_none(),
                "another version"
            );
        });
        assert_eq!(forget("a.png", false), ["d.drawio"]);
        assert!(forget("a.png", false).is_empty());
    }
}

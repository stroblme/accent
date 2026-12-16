//! PDF rendering, reading and editing, separated from the window's commands.
//!
//! `render` owns pdfium on a worker; `protocol` carries requests and replies. `view` paints
//! cached tiles without calling pdfium; `geometry` lays them out and `cache` budgets them.
//! `tab` owns reading state, with `input`, `reply` and `disk` handling input, results and files.
//! `tools` and `ring` provide drawing geometry and options, `typed` the Text tool's editor;
//! `field` the form fields a reader fills in; `comment` shows annotations, and `loupe` enlarges
//! the line a finger or a pen selects on.
//! `drop` and the thumbnail strip (`crate::organize`) edit pages, and `drop` and `clipboard` put
//! pictures from outside on them, read by `pictures`, a copy offering others the picture
//! `copied` draws of it; `elsewhere` reads the pages of other PDFs
//! a link preview shows; `export` writes print/export copies,
//! `source` supplies SyncTeX, and `window` integrates PDF tabs and commands with the app.
//!
//! Re-exports preserve the window's `pdfview::` and `pdftab::` names.

pub mod cache;
mod clipboard;
mod comment;
mod copied;
mod disk;
mod drop;
mod elsewhere;
pub mod export;
mod field;
pub mod geometry;
mod input;
mod loupe;
mod pictures;
pub mod preview;
pub mod protocol;
pub mod render;
mod reply;
pub mod ring;
pub mod selection;
mod source;
pub mod tab;
pub mod tools;
mod typed;
pub mod view;
mod window;

pub use cache::{LOWRES_W, TILE, TileKey, Want};
pub use geometry::{Anchor, PdfZoom, Span, Unit, zoom_label};
pub use protocol::{Highlights, Reply};
pub use ring::Choice;
pub use tools::{Mode, shape_of};
pub use view::PdfView;

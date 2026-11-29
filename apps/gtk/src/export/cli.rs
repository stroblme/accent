//! `accent --export FILE`: a file written out as its Export as… writes it, from the command line
//! (DESIGN.md, Command line). Answered by the launching process before GApplication, so it opens
//! no window and never reaches a running instance; it needs a display all the same, since GTK
//! lays out the text it draws. Pictures on the web are drawn as their boxes and left as links: a
//! download per export would tie what it writes to the network.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use accent_core::config::{Config, config_path};
use accent_core::index::{Index, default_db_path};
use accent_drawio::File;
use gtk::glib;

use super::Export;
use super::html::{Csp, Paper, page_of};
use crate::assets::Resolve;
use crate::diagram::files::Files;
use crate::diagram::render::{self, Area, Pictures};
use crate::preview::Wiring;
use crate::work::Slices;

/// What `accent --export` was asked for.
#[derive(Default)]
struct Asked {
    /// `-` for stdin.
    file: OsString,
    /// `-` for stdout.
    out: Option<OsString>,
    format: Option<Export>,
    /// Counted from 1.
    page: Option<usize>,
    /// A PNG's longer side at most, in pixels.
    max_size: Option<usize>,
    /// The vault FILE is in, which its pictures are found in.
    vault: Option<OsString>,
}

/// Where an export goes.
enum Dest {
    /// Beside FILE, named as Export as… names it.
    Beside,
    File(PathBuf),
    Stdout,
}

/// `accent --export FILE [-o OUT] [--format F] [--page N] [--max-size PX] [--vault DIR]`, `None`
/// for any other launch.
pub fn command(mut args: impl Iterator<Item = OsString>) -> Option<glib::ExitCode> {
    if args.nth(1)? != "--export" {
        return None;
    }
    let done = parse(args).and_then(|asked| {
        let file = asked.file.to_string_lossy();
        export(&asked).map_err(|why| format!("cannot export {file}: {why}"))
    });
    Some(match done {
        Ok(()) => glib::ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("accent: {why}");
            glib::ExitCode::FAILURE
        }
    })
}

fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Asked, String> {
    let (mut asked, mut file) = (Asked::default(), None);
    while let Some(arg) = args.next() {
        let mut value = |flag| {
            args.next()
                .ok_or_else(|| format!("{flag} takes a value; see accent --help"))
        };
        match arg.to_str() {
            Some("-o") => asked.out = Some(value("-o")?),
            Some("--format") => {
                let format = format_named(&value("--format")?);
                asked.format = Some(format.ok_or("--format takes pdf, html, png or svg")?);
            }
            Some("--page") => {
                let page = count(&value("--page")?).ok_or("--page takes a number from 1")?;
                asked.page = Some(page);
            }
            Some("--max-size") => {
                let size = count(&value("--max-size")?).ok_or("--max-size takes pixels")?;
                asked.max_size = Some(size);
            }
            Some("--vault") => asked.vault = Some(value("--vault")?),
            Some(option) if option.starts_with('-') && option != "-" => {
                return Err(format!("unknown option {option}; see accent --help"));
            }
            _ if file.is_none() => file = Some(arg),
            _ => return Err("--export takes one FILE; see accent --help".to_string()),
        }
    }
    asked.file = file.ok_or("--export takes a FILE; see accent --help")?;
    Ok(asked)
}

/// A whole number above 0.
fn count(arg: &OsStr) -> Option<usize> {
    arg.to_str()?.parse().ok().filter(|&n| n > 0)
}

/// The format `--format`'s value or a file's extension names.
fn format_named(name: &OsStr) -> Option<Export> {
    match name.to_str()?.to_ascii_lowercase().as_str() {
        "pdf" => Some(Export::Pdf),
        "html" => Some(Export::Html),
        "png" => Some(Export::Png),
        "svg" => Some(Export::Svg),
        _ => None,
    }
}

fn export(asked: &Asked) -> Result<(), String> {
    let stdin = asked.file == "-";
    let dest = match &asked.out {
        Some(out) if out == "-" => Dest::Stdout,
        Some(out) => Dest::File(out.into()),
        // What is read from stdin has no name to put beside.
        None if stdin => Dest::Stdout,
        None => Dest::Beside,
    };
    let format = match (asked.format, &dest) {
        (Some(format), _) => Some(format),
        (None, Dest::File(out)) => {
            let format = out.extension().and_then(format_named);
            Some(format.ok_or("OUT's name says no format: give --format")?)
        }
        (None, Dest::Stdout) => return Err("stdout says no format: give --format".into()),
        (None, Dest::Beside) => None,
    };
    let (bytes, path) = match stdin {
        true => {
            let mut bytes = Vec::new();
            std::io::stdin().read_to_end(&mut bytes).map_err(say)?;
            (bytes, None)
        }
        false => {
            let path = Path::new(&asked.file).canonicalize().map_err(say)?;
            (std::fs::read(&path).map_err(say)?, Some(path))
        }
    };
    let root = match &asked.vault {
        Some(dir) => Some(
            Path::new(dir)
                .canonicalize()
                .map_err(|e| format!("{}: {e}", dir.to_string_lossy()))?,
        ),
        None => None,
    };
    // The file as the app knows it: by its path in the vault, or by its whole path outside one.
    let key = match (&path, &root) {
        (Some(path), Some(root)) => {
            let rel = path
                .strip_prefix(root)
                .map_err(|_| "it is not in --vault's folder")?;
            Some(rel.to_string_lossy().into_owned())
        }
        (Some(path), None) => Some(path.to_string_lossy().into_owned()),
        (None, _) => None,
    };
    let resolve: Arc<Resolve> = match root {
        Some(root) => in_vault(root),
        None => Arc::new(|_: &str| None),
    };
    let name = key.as_deref().unwrap_or_default();
    let text = String::from_utf8_lossy(&bytes);
    let (bytes, offered) = if stdin || accent_core::path::holds_diagram(name, &text) {
        diagram(&bytes, key.as_deref(), resolve, format, asked)?
    } else if accent_core::path::file_type(name) == accent_core::path::FileType::Pdf {
        return Err("a PDF exports from its tab".into());
    } else {
        let what = match accent_core::path::holds_notebook(name, &text) {
            true => "a notebook",
            false => "a note",
        };
        let paper = Paper::of_file(name, text.into_owned())
            .ok_or("accent exports a note, a notebook or a diagram")??;
        note(paper, name, what, resolve, format, asked)?
    };
    let dest = match (dest, &path) {
        (Dest::Beside, Some(path)) => Dest::File(path.with_file_name(offered)),
        (dest, _) => dest,
    };
    match dest {
        Dest::File(dest) => {
            if let Some(path) = &path
                && dest.canonicalize().is_ok_and(|dest| dest == *path)
            {
                return Err("it would be written over itself".into());
            }
            accent_core::fs::write_bytes(&dest, &bytes, None)
                .map(drop)
                .map_err(say)
        }
        _ => std::io::stdout().write_all(&bytes).map_err(say),
    }
}

/// How a file of the vault at `root` is found, as the window finds it (`App::asset_resolver`): by
/// its path, else by its bare name through the index the app keeps for the vault, read alone and
/// never brought up to date (by path alone where there is none), and held to the root once links
/// are followed.
fn in_vault(root: PathBuf) -> Arc<Resolve> {
    let index = Index::open_read_only(&default_db_path(&root)).ok();
    let index = index.map(Mutex::new);
    Arc::new(move |rel: &str| {
        let key = match root.join(rel).exists() {
            true => rel.to_string(),
            false => index.as_ref()?.lock().ok()?.resolve_target(rel).ok()??,
        };
        let path = root.join(&key).canonicalize().ok()?;
        path.starts_with(&root).then_some((key, path))
    })
}

/// A diagram drawn as Export as… draws it, and the name that offers: a PDF of every page, or of
/// the one `--page` names, unless `format` says a PNG or an SVG of one page, the first unless
/// said. The pictures it names by a path are read beside `key` through `resolve`; from stdin it
/// has none.
fn diagram(
    bytes: &[u8],
    key: Option<&str>,
    resolve: Arc<Resolve>,
    format: Option<Export>,
    asked: &Asked,
) -> Result<(Vec<u8>, String), String> {
    let file = File::from_bytes(bytes).map_err(say)?;
    let total = file.pages.len();
    let page = match asked.page {
        Some(n) if n <= total => Some(n - 1),
        Some(n) => return Err(format!("there is no page {n}, of {total}")),
        None => None,
    };
    let format = format.unwrap_or(Export::Pdf);
    let (page, ext) = match format {
        Export::Pdf => (page, "pdf"),
        Export::Png => (Some(page.unwrap_or(0)), "png"),
        Export::Svg => (Some(page.unwrap_or(0)), "svg"),
        Export::Html => return Err("a diagram exports as PDF, PNG or SVG".into()),
    };
    if asked.max_size.is_some() && ext != "png" {
        return Err("--max-size is for a PNG".into());
    }
    let named = page.and_then(|i| render::page_name(&file, i));
    let offered = render::export_name(key.unwrap_or_default(), named, ext);
    gtk::init().map_err(|e| format!("there is no display to draw on ({e})"))?;
    let files = key.map(|key| Files::new(resolve, key));
    let max = asked.max_size.map(|px| px as f64);
    // No main loop runs yet: this one runs while the pages are drawn and encoded.
    let drawn = glib::MainContext::default().block_on(async {
        if let Some(files) = &files {
            files.fetch(&file).await;
        }
        let pictures = Pictures {
            web: false,
            files: files.as_ref(),
        };
        let slices = Slices::new();
        let one = page.unwrap_or(0);
        match format {
            Export::Png => render::png(&file, one, pictures, max, &slices).await,
            Export::Svg => render::svg(&file, one, Area::Drawing, pictures, &slices).await,
            _ => render::pdf(&file, page, pictures, &slices, |_, _| {}).await,
        }
    })?;
    Ok((drawn, offered))
}

/// A note or a notebook, `what`, as the page Export as HTML… writes, in the paper stylesheet
/// the config says, or a note as the PDF Export as PDF… writes, in its Preview Font and on its
/// Paper Size; its pictures found through `resolve`, and the name that offers.
fn note(
    paper: Paper,
    key: &str,
    what: &str,
    resolve: Arc<Resolve>,
    format: Option<Export>,
    asked: &Asked,
) -> Result<(Vec<u8>, String), String> {
    let format = format.unwrap_or(Export::Html);
    match format {
        Export::Html => {}
        Export::Pdf if paper.note().is_some() => {}
        _ if paper.note().is_some() => return Err(format!("{what} exports as HTML or PDF")),
        _ => return Err(format!("{what} exports as HTML")),
    }
    if asked.page.is_some() || asked.max_size.is_some() {
        return Err("--page and --max-size are for a diagram".into());
    }
    let stem = Path::new(key)
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy();
    adw::init().map_err(|e| format!("there is no display to lay it out on ({e})"))?;
    crate::build::install_icons();
    // Read alone: a config that does not parse is the app's to set aside, not an export's.
    let config = Config::read(&config_path()).unwrap_or_default();
    if let Export::Pdf = format {
        let note = paper.note().ok_or("a notebook exports as HTML")?;
        let wiring = wiring(resolve);
        let (font, setup) = (config.preview_font.as_deref(), super::page_setup(&config));
        let slices = Slices::new();
        let pdf = super::paper::pdf(note, &wiring, font, &setup, &slices, |_, _| {});
        let bytes = glib::MainContext::default().block_on(pdf)?;
        return Ok((bytes, format!("{stem}.pdf")));
    }
    let offered = format!("{stem}.html");
    let css = super::css::paper_css(&config);
    let web = HashSet::new();
    let html =
        glib::MainContext::default().block_on(page_of(paper, css, resolve, &web, Csp::File))?;
    Ok((html.into_bytes(), offered))
}

/// What a note's sheet reaches from the command line: its pictures through `resolve`, the rest
/// nothing, with no window to follow a link in nor a vault to ask a saved search.
fn wiring(resolve: Arc<Resolve>) -> Wiring {
    let nowhere = || -> std::rc::Rc<dyn Fn(&str)> { std::rc::Rc::new(|_: &str| {}) };
    Wiring {
        resolve,
        inverted: Default::default(),
        web: Default::default(),
        on_open: nowhere(),
        on_tag: nowhere(),
        on_search: nowhere(),
        on_invert: nowhere(),
        search: Arc::new(|_: &str, _| None),
    }
}

fn say(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(args: &[&str]) -> Result<Asked, String> {
        parse(args.iter().map(OsString::from))
    }

    #[test]
    fn a_dash_is_stdin_or_stdout_and_pages_count_from_one() {
        let a = asked(&["-", "-o", "-", "--format", "PNG", "--page", "2"]).unwrap();
        assert_eq!(a.file, "-");
        assert_eq!(a.out.as_deref(), Some(OsStr::new("-")));
        assert!(matches!(a.format, Some(Export::Png)));
        assert_eq!(a.page, Some(2));
        for wrong in [
            &["a.drawio", "--page", "0"][..],
            &["a.drawio", "--max-size", "x"],
            &["a.drawio", "--format", "jpeg"],
            &["a.drawio", "--pages", "1"],
            &["a.drawio", "b.drawio"],
            &["a.drawio", "-o"],
            &[],
        ] {
            assert!(asked(wrong).is_err(), "{wrong:?}");
        }
    }
}

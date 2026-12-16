//! One palette for commands, files, symbols, tags and vaults.
//!
//! Callers choose the initial mode; `>`, `#` and `@` switch modes while typing. Command rows
//! list every command that applies to the window as it stands, bound or not, its accelerator a
//! button that rebinds it; Keyboard Shortcuts (`shortcuts.rs`) lists the bound ones.
//!
//! File mode opens immediately with recently opened and modified files, matching the full
//! list only after typing. Debouncing prevents a full match being queued for every character.

use crate::actions;
use crate::start;
use crate::widgets::{Debounce, status_page};
use accent_api::SymbolName;
use accent_core::fuzzy::{self, Corpus};
use accent_core::path::{basename, parent_dir};
use adw::prelude::*;
use gtk::glib;
use gtk::{gdk, gio, pango};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

pub(crate) mod window;

/// The two rows that close the Open Recent list: the ways to a vault that is not in it.
const OPENERS: [&str; 2] = ["app.open-local", "app.open-remote"];

/// Beyond this the list stops being scannable and nucleo's single-threaded matcher starts to show.
pub const MAX_RESULTS: usize = 200;
/// Long enough to swallow a burst of keystrokes, short enough to feel immediate.
const DEBOUNCE: Duration = Duration::from_millis(50);
/// How many rows Page Up and Page Down move by: what the 420 px dialog shows at once.
const PAGE: u32 = 10;
/// The rows the list is handed as the dialog opens, a screenful and the one below it, and then
/// each frame until it has them all ([`grow`]).
const SCREENFUL: u32 = PAGE + 1;
/// The list takes the rest of its rows once the dialog has opened, which libadwaita's spring
/// settles about 400 ms after it is presented, so that no frame of the opening makes them.
const GROW_AFTER: Duration = Duration::from_millis(450);
/// The dialog's size in every mode, which the `Ctrl+Tab` card takes too (`switcher.rs`).
pub const SIZE: (i32, i32) = (560, 420);

/// The size the dialog takes in a window `width` by `height`: [`SIZE`] where it fits, or the room
/// a floating `AdwDialog` leaves free round it, 30 px a side across and 20 down and up.
/// libadwaita widens that room past 720 px (`adw-floating-sheet.c`), where it never reaches
/// a dialog this size.
pub fn size_in(width: i32, height: i32) -> (i32, i32) {
    (SIZE.0.min(width - 60), SIZE.1.min(height - 40))
}

/// One thing the palette can offer.
pub enum Item {
    /// Any vault file by relative path, including source files for name-based navigation.
    File(String),
    /// Missing linked note at the path New File would create.
    Missing(String),
    /// An ignored note outside the index, marked as such but still openable.
    Ignored(String),
    /// A file found by another name, a note's frontmatter alias or a second path to the file:
    /// the name that matched, and the file.
    Alias { name: String, rel: String },
    /// A `GAction` on the window, with the label and accelerator to show.
    Command {
        action: String,
        label: String,
        /// All bound accelerators, first shown; keep the full list for rebinding and clash detection.
        accels: Vec<String>,
        /// Position in the window's recently-run list, if it is in it at all. Lower is newer.
        recent: Option<usize>,
        /// Reason a disabled action is greyed out, shown in its row.
        why: Option<String>,
        /// Whether command mode lists it: it applies to the window as it stands, or says `why`
        /// not. One left out still holds its chords, which a rebind may not take.
        listed: bool,
    },
    /// A tag to filter by.
    Tag(String),
    /// A declaration the index holds, to open its file at.
    Symbol(SymbolName),
    /// A recent vault to switch to, by the key it is stored under: a canonical path, or an
    /// `ssh://` address for one on another machine.
    Vault(String),
}

impl Item {
    /// The text the palette matches against and shows first in the row.
    fn text(&self) -> &str {
        match self {
            Item::File(rel) | Item::Missing(rel) | Item::Ignored(rel) => rel,
            Item::Alias { name, .. } => name,
            Item::Command { label, .. } => label,
            Item::Tag(tag) => tag,
            Item::Symbol(symbol) => &symbol.name,
            Item::Vault(key) => key,
        }
    }
}

/// Where the three modes get their rows.
pub struct Sources {
    /// Initial browse list: window-open history followed by index modification times.
    /// Not matched; sync or checkout mtimes are distinct from user-open history.
    pub recent: Vec<String>,
    /// User-open history, newest first, for typed-query recency ranking. Include
    /// unindexed files through [`with_history`].
    pub mru: Vec<String>,
    pub files: Files,
    pub commands: Vec<Item>,
    pub tags: Rc<Vec<String>>,
    /// The recent vaults this window can switch to, newest first, the one it is on left out.
    /// Names the config already holds, pruned of folders that have gone.
    pub vaults: Vec<String>,
    /// Widget-owned chords excluded from rebinding to prevent silently shadowed commands.
    pub taken: Vec<(String, String)>,
    /// Bind an action to a new set of accelerators, or to its default when given `None`. Returns
    /// what is in force afterwards, so the row can be redrawn without asking again.
    pub on_rebind: Box<Rebind>,
    /// Ask the window for Go to Symbol's list, which a [`Refill`] hands over: called while
    /// [`Files::symbols`] is `None`.
    pub on_symbols: Box<dyn Fn()>,
    /// Remove a recent key, then run the callback: immediate for vaults, after confirmed
    /// shell teardown for terminal sessions, never on cancellation (`Shell::remove_recent`).
    pub on_forget: Box<Forget>,
}

/// Shared ranking corpus: files before `real`, then missing linked notes; ignored
/// notes marked by [`with_ignored`], and `(name, file)` pairs ranked by name: frontmatter
/// aliases and second paths to files.
#[derive(Clone, Default, PartialEq)]
pub struct Files {
    pub paths: Rc<Vec<String>>,
    pub real: usize,
    pub ignored: Rc<HashSet<String>>,
    pub aliases: Rc<Vec<(String, String)>>,
    /// Every declaration the index holds, for Go to Symbol: `None` until `@` is first typed in
    /// the window.
    pub symbols: Option<Rc<Vec<SymbolName>>>,
}

/// Hand an open dialog the window's files as they are now. See [`present`].
pub type Refill = Box<dyn Fn(Files)>;

/// Remove the recent vault `key`, then run the callback once its row may go.
pub type Forget = dyn Fn(&str, Box<dyn FnOnce()>);

/// Bind `action` to `accels`, or to its default when they are `None`; yields what is in force.
pub type Rebind = dyn Fn(&str, Option<Vec<String>>) -> Vec<String>;

/// Which of the lists the palette is showing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Files,
    Commands,
    Tags,
    Symbols,
    Vaults,
}

impl Mode {
    /// Header title. An empty entry says nothing about the mode, so the header has to.
    fn title(self) -> &'static str {
        match self {
            Mode::Files => "Go to File",
            Mode::Commands => "Run Command",
            Mode::Tags => "Filter by Tag",
            Mode::Symbols => "Go to Symbol",
            Mode::Vaults => "Open Recent",
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            Mode::Files => "Search files…",
            Mode::Commands => "Run a command…",
            Mode::Tags => "Filter by tag…",
            Mode::Symbols => "Search symbols…",
            Mode::Vaults => "Search recent vaults…",
        }
    }
}

/// Move the highlight with arrows, [`PAGE`]-sized jumps, Home or End while focus
/// stays in search. Return `None` for keys the entry should handle.
fn step(key: gdk::Key, at: u32, n: u32) -> Option<u32> {
    if n == 0 {
        return None;
    }
    let last = n - 1;
    match key {
        gdk::Key::Down | gdk::Key::KP_Down => Some((at + 1).min(last)),
        gdk::Key::Up | gdk::Key::KP_Up => Some(at.saturating_sub(1)),
        gdk::Key::Page_Down | gdk::Key::KP_Page_Down => Some((at + PAGE).min(last)),
        gdk::Key::Page_Up | gdk::Key::KP_Page_Up => Some(at.saturating_sub(PAGE)),
        gdk::Key::Home | gdk::Key::KP_Home => Some(0),
        gdk::Key::End | gdk::Key::KP_End => Some(last),
        _ => None,
    }
}

/// Split a raw query into its mode and the text to search for, starting from `opened_in`.
///
/// Only the *leading* character switches modes, so "notes > misc" stays whatever the palette was
/// opened as, and a command search does not fall back to file search once the user deletes the `>`
/// they never had to type.
fn parse_query(raw: &str, opened_in: Mode) -> (Mode, &str) {
    match raw.as_bytes().first() {
        Some(b'>') => (Mode::Commands, &raw[1..]),
        Some(b'#') => (Mode::Tags, &raw[1..]),
        Some(b'@') => (Mode::Symbols, &raw[1..]),
        _ => (opened_in, raw),
    }
}

/// Return matching `haystacks` indices, best first, capped at [`MAX_RESULTS`].
///
/// Core [`fuzzy::rank`] keeps GTK completion and Android file ranking consistent. Window-local
/// `recent` boosts frequently used commands.
fn rank(
    haystacks: &[impl AsRef<str>],
    recent: &[Option<usize>],
    query: &str,
    corpus: Corpus,
) -> Vec<usize> {
    let mut hits = fuzzy::rank(haystacks, recent, query, corpus);
    hits.truncate(MAX_RESULTS);
    hits
}

/// Whether an Open Recent query names an opener, which then leads the vaults instead of
/// following them.
fn names_opener(query: &str, label: &str) -> bool {
    !query.trim().is_empty() && !rank(&[label], &[], query, Corpus::Words).is_empty()
}

/// Rank declarations by name with Go to File's matcher, the index's order (a test's last, then
/// the shorter name) breaking ties. `Type::name` and `Type.name` keep to a type's declarations,
/// case aside, and rank by the member's name.
fn rank_symbols(symbols: &[SymbolName], query: &str) -> Vec<Rc<Item>> {
    let query = query.trim();
    let (container, name) = match query.rsplit_once("::").or_else(|| query.rsplit_once('.')) {
        Some((c, n)) if !c.is_empty() => (c.rsplit([':', '.']).next(), n),
        _ => (None, query),
    };
    let held: Vec<&SymbolName> = match container {
        Some(c) => symbols
            .iter()
            .filter(|s| {
                s.container
                    .as_ref()
                    .is_some_and(|t| t.eq_ignore_ascii_case(c))
            })
            .collect(),
        None => symbols.iter().collect(),
    };
    let names: Vec<&str> = held.iter().map(|s| s.name.as_str()).collect();
    rank(&names, &[], name, Corpus::Words)
        .into_iter()
        .map(|i| Rc::new(Item::Symbol(held[i].clone())))
        .collect()
}

/// Map corpus entries to MRU positions for [`rank`], avoiding a history scan per vault file.
fn places(corpus: &[String], mru: &[String]) -> Vec<Option<usize>> {
    let at: HashMap<&str, usize> = mru
        .iter()
        .enumerate()
        .map(|(i, rel)| (rel.as_str(), i))
        .collect();
    corpus
        .iter()
        .map(|rel| at.get(rel.as_str()).copied())
        .collect()
}

/// Rank indexed files, then unindexed files from `opened`, then remaining missing
/// linked notes. Reuse the shared corpus when history adds nothing. Files outside
/// the vault remain only on the initial browse page, and a second path to a file, which
/// one of `aliases` names, is its alias row alone.
fn with_history(
    files: &Rc<Vec<String>>,
    real: usize,
    opened: &[String],
    aliases: &[(String, String)],
) -> (Rc<Vec<String>>, usize) {
    let opened: Vec<&str> = opened
        .iter()
        .map(String::as_str)
        .filter(|rel| !Path::new(rel).is_absolute())
        .filter(|rel| !aliases.iter().any(|(name, _)| name == rel))
        .collect();
    let wanted: HashSet<&str> = opened.iter().copied().collect();
    let held: HashSet<&str> = files[..real]
        .iter()
        .map(String::as_str)
        .filter(|rel| wanted.contains(rel))
        .collect();
    let added: Vec<&str> = opened
        .into_iter()
        .filter(|rel| !held.contains(rel))
        .collect();
    if added.is_empty() {
        return (files.clone(), real);
    }
    let mut corpus = files[..real].to_vec();
    corpus.extend(added.iter().map(|rel| rel.to_string()));
    let end = corpus.len();
    let missing = files[real..]
        .iter()
        .filter(|rel| !added.contains(&rel.as_str()));
    corpus.extend(missing.cloned());
    (Rc::new(corpus), end)
}

/// Append unique ignored notes after indexed files so indexed paths lead on equal scores.
pub fn with_ignored(files: &mut Vec<String>, ignored: Vec<String>) -> HashSet<String> {
    let added: Vec<String> = {
        let held: HashSet<&str> = files.iter().map(String::as_str).collect();
        ignored
            .into_iter()
            .filter(|rel| !held.contains(rel.as_str()))
            .collect()
    };
    files.extend(added.iter().cloned());
    added.into_iter().collect()
}

/// A file's row, which says so when the note is in a folder git ignores.
fn file_item(ignored: &HashSet<String>, rel: &String) -> Rc<Item> {
    Rc::new(match ignored.contains(rel) {
        true => Item::Ignored(rel.clone()),
        false => Item::File(rel.clone()),
    })
}

/// Return row `at`'s text for restoring selection after reranking.
fn text_at(rows: &impl IsA<gio::ListModel>, at: u32) -> Option<String> {
    let boxed = rows.item(at).and_downcast::<glib::BoxedAnyObject>()?;
    Some(boxed.borrow::<Rc<Item>>().text().to_string())
}

/// Format `<Control>p` as `Ctrl+P` using this GTK build's spelling.
/// `gtk::ShortcutLabel` is deprecated since GTK 4.18.
pub(crate) fn accel_label(accel: &str) -> Option<String> {
    let (key, mods) = gtk::accelerator_parse(accel)?;
    Some(gtk::accelerator_get_label(key, mods).into())
}

/// Find shortcut clashes from effective rows, including conflicts introduced by hand-edited config.
/// A chord is a clash only between holders that may not share it ([`actions::may_share`]), and
/// always with one of `widgets`, the chords the tab bar keeps ([`Sources::taken`]).
fn conflicts(items: &[Rc<Item>], widgets: &[(String, String)]) -> HashSet<String> {
    let mut seen: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut twice = HashSet::new();
    for item in items {
        let Item::Command { action, accels, .. } = &**item else {
            continue;
        };
        for accel in accels {
            let holders = seen.entry(accel).or_default();
            if widgets.iter().any(|(held, _)| held == accel)
                || holders
                    .iter()
                    .any(|other| !actions::may_share(other, action))
            {
                twice.insert(accel.clone());
            }
            holders.push(action);
        }
    }
    twice
}

/// What `item`'s row shows now: a row is drawn again in place for each query, so its buttons act
/// on what it shows when clicked.
fn bound(item: &glib::WeakRef<gtk::ListItem>) -> Option<Rc<Item>> {
    let boxed = item
        .upgrade()?
        .item()
        .and_downcast::<glib::BoxedAnyObject>()?;
    let shown = boxed.borrow::<Rc<Item>>().clone();
    Some(shown)
}

/// Open rebinding from the accelerator button of `item`'s Command row; command mode is also the
/// shortcuts reference. [`show_accels`] puts the command's chord on it.
fn accel_button(item: &gtk::ListItem, rebind: &Rc<dyn Fn(&str)>) -> gtk::Button {
    let keys = adw::ShortcutLabel::new("");
    // An unbound command still lists; the button is what says it can be given a shortcut.
    keys.set_disabled_text("Set…");
    let button = gtk::Button::builder()
        .name("keys")
        .child(&keys)
        .valign(gtk::Align::Center)
        .css_classes(["flat", "caption"])
        .build();
    button.connect_clicked({
        let (rebind, item) = (rebind.clone(), item.downgrade());
        move |_| {
            if let Some(Item::Command { action, .. }) = bound(&item).as_deref() {
                rebind(action);
            }
        }
    });
    button
}

/// Show `accels` on an accelerator button, marked where one of them is bound twice.
fn show_accels(button: &gtk::Button, accels: &[String], conflicts: &HashSet<String>) {
    let Some(keys) = button.child().and_downcast::<adw::ShortcutLabel>() else {
        return;
    };
    // A chord GTK cannot read shows as none, so the button still offers to set one.
    let shown = accels
        .first()
        .filter(|a| gtk::accelerator_parse(a.as_str()).is_some());
    let clashes = accels.iter().any(|a| conflicts.contains(a));
    keys.set_accelerator(shown.map_or("", String::as_str));
    button.set_tooltip_text(Some(match clashes {
        true => "Change Shortcut (bound twice)",
        false => "Change Shortcut",
    }));
    // The label is dimmed, not the button, so its hover is every flat button's; AdwShortcutLabel
    // dims its own "Set…".
    match clashes {
        true => button.add_css_class("error"),
        false => button.remove_css_class("error"),
    }
    match !clashes && shown.is_some() {
        true => keys.add_css_class("dimmed"),
        false => keys.remove_css_class("dimmed"),
    }
}

/// Always-visible removal button for keyboard and touch access. Vault entries need
/// no confirmation; terminal sessions confirm before ending shells (`Shell::remove_recent`).
fn forget_button(item: &gtk::ListItem, forget: &Rc<dyn Fn(&str)>) -> gtk::Button {
    let button = gtk::Button::builder()
        .name("forget")
        .icon_name("user-trash-symbolic")
        .tooltip_text("Remove from Recents")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    button.connect_clicked({
        let (forget, item) = (forget.clone(), item.downgrade());
        move |_| {
            if let Some(Item::Vault(key)) = bound(&item).as_deref() {
                forget(key);
            }
        }
    });
    button
}

/// Build a row with icon, name, dim directory and a trailing accelerator slot.
///
/// The directory expands to align accelerators; `.navigation-sidebar` supplies row sizing.
/// What the slot shows, a marker, an accelerator button or a trash button, is built the first time
/// a row shows it and kept, hidden while the row shows something else: a row is drawn again for
/// each query, and building its button anew each time held the main thread 33–40 ms for 152 recent
/// vaults against at most 9 ms kept (`ACCENT_BENCH_SWITCHER=typed:open-recent,150;host;ho`).
/// Every list item set up goes into `drawn`, whose rows `show` draws again.
fn row_factory(
    rebind: Rc<dyn Fn(&str)>,
    forget: Rc<dyn Fn(&str)>,
    conflicts: Rc<RefCell<HashSet<String>>>,
    drawn: Rc<RefCell<Vec<glib::WeakRef<gtk::ListItem>>>>,
) -> gtk::SignalListItemFactory {
    let home = glib::home_dir();
    crate::widgets::factory(
        move |item| {
            drawn.borrow_mut().push(item.downgrade());
            let row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(6)
                .build();
            let name = gtk::Label::builder()
                .xalign(0.0)
                .ellipsize(pango::EllipsizeMode::End)
                .build();
            let dir = gtk::Label::builder()
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(pango::EllipsizeMode::Middle)
                .css_classes(["dimmed"])
                .build();
            let slot = gtk::Box::builder().valign(gtk::Align::Center).build();
            row.append(&gtk::Image::new());
            row.append(&name);
            row.append(&dir);
            row.append(&slot);
            row
        },
        move |row: &gtk::Box, item| {
            let Some(boxed) = item.item().and_downcast::<glib::BoxedAnyObject>() else {
                return;
            };
            let Some(icon) = row.first_child().and_downcast::<gtk::Image>() else {
                return;
            };
            let (Some(name), Some(dir), Some(slot)) = (
                icon.next_sibling().and_downcast::<gtk::Label>(),
                icon.next_sibling()
                    .and_then(|w| w.next_sibling())
                    .and_downcast::<gtk::Label>(),
                row.last_child().and_downcast::<gtk::Box>(),
            ) else {
                return;
            };
            row.set_sensitive(true);
            let entry: Rc<Item> = boxed.borrow::<Rc<Item>>().clone();
            let end = match &*entry {
                Item::Missing(_) | Item::Ignored(_) => "marker",
                Item::Command { .. } => "keys",
                Item::Vault(_) => "forget",
                _ => "",
            };
            let mut kept = None;
            let mut child = slot.first_child();
            while let Some(widget) = child {
                let shown = widget.widget_name() == end;
                widget.set_visible(shown);
                if shown {
                    kept = Some(widget.clone());
                }
                child = widget.next_sibling();
            }
            // A file has the Files tree's icon, so a row reads the same in both places; a recent
            // vault has the start screen's, where it has one.
            icon.set_visible(matches!(
                &*entry,
                Item::File(_) | Item::Missing(_) | Item::Ignored(_) | Item::Alias { .. }
            ));
            match &*entry {
                // A note row reads as basename first, directory after: a vault full of `index.md`
                // files is unreadable the other way round.
                Item::File(rel) => {
                    icon.set_icon_name(Some(crate::doc::icon_for(rel)));
                    name.set_text(basename(rel));
                    dir.set_text(parent_dir(rel));
                }
                // The same row, and at its end, where a command keeps its shortcut, what it is not.
                Item::Missing(rel) | Item::Ignored(rel) => {
                    icon.set_icon_name(Some(crate::doc::icon_for(rel)));
                    name.set_text(basename(rel));
                    dir.set_text(parent_dir(rel));
                    let what = match &*entry {
                        Item::Missing(_) => "Not created",
                        _ => "Ignored",
                    };
                    let marker = kept.and_downcast::<gtk::Label>().unwrap_or_else(|| {
                        let marker = gtk::Label::builder()
                            .name("marker")
                            .css_classes(["dimmed"])
                            .build();
                        slot.append(&marker);
                        marker
                    });
                    marker.set_text(what);
                }
                // The name that matched, then the file it names, whole: the name says nothing of
                // where the file is.
                Item::Alias { name: alias, rel } => {
                    icon.set_icon_name(Some(crate::doc::icon_for(rel)));
                    name.set_text(alias);
                    dir.set_text(rel);
                }
                Item::Command {
                    label, accels, why, ..
                } => {
                    name.set_text(label);
                    dir.set_text(why.as_deref().unwrap_or(""));
                    row.set_sensitive(why.is_none());
                    let keys = kept.and_downcast::<gtk::Button>().unwrap_or_else(|| {
                        let keys = accel_button(item, &rebind);
                        slot.append(&keys);
                        keys
                    });
                    show_accels(&keys, accels, &conflicts.borrow());
                }
                Item::Tag(tag) => {
                    name.set_text(tag);
                    dir.set_text("");
                }
                // The kind's glyph, the name, then the type it is in and where.
                Item::Symbol(symbol) => {
                    icon.set_icon_name(Some(crate::lang::declaration_icon(symbol.kind)));
                    icon.set_visible(true);
                    name.set_text(&symbol.name);
                    let place = format!("{}:{}", symbol.rel_path, symbol.line);
                    dir.set_text(&match &symbol.container {
                        Some(container) => format!("{container} · {place}"),
                        None => place,
                    });
                }
                // The reading the start screen's recent list gives a vault: a local one named by its
                // folder and placed by its path, a remote one by its host and the path on that host.
                Item::Vault(key) => {
                    let (title, subtitle) = start::labels(Path::new(key), Some(home.as_path()));
                    if let Some(name) = start::row_icon(Path::new(key)) {
                        icon.set_icon_name(Some(name));
                        icon.set_visible(true);
                    }
                    name.set_text(&title);
                    dir.set_text(&subtitle);
                    if kept.is_none() {
                        slot.append(&forget_button(item, &forget));
                    }
                }
            }
        },
    )
}

/// Hand `slice` a screenful more of its model's rows each frame, between frames, until it has them
/// all, then every row as it comes. Each row the list holds costs the frame it is made in about
/// 0.7 ms of the main thread, which with Open Recent's 79 rows held the dialog's first frame back
/// by 50 ms (`ACCENT_BENCH_SWITCHER=opening:`), and the Search pane hands its rows over so too
/// (`Search::grow`).
fn grow(list: &gtk::ListView, slice: &gtk::SliceListModel) {
    let slice = slice.clone();
    list.add_tick_callback(move |_, _| {
        if slice.size() >= slice.model().map_or(0, |model| model.n_items()) {
            slice.set_size(u32::MAX);
            return glib::ControlFlow::Break;
        }
        let slice = slice.clone();
        glib::idle_add_local_once(move || slice.set_size(slice.size().saturating_add(SCREENFUL)));
        glib::ControlFlow::Continue
    });
}

/// Explain desktop/editor-owned shortcuts; actual interception depends on the user's setup.
const RESERVED: &str = "Super, Alt+Tab, Ctrl+Alt and F1 belong to the desktop, and Ctrl+Z, Ctrl+A \
                        and Ctrl+X/C/V to the editor.";

/// Ask for one chord for `label`. `taken` is every accelerator already in use with the command
/// holding it, so a clash is refused by name instead of quietly shadowing the other command.
///
/// `on_done` is called with the accelerators to store: one chord, an empty list for "no shortcut",
/// or `None` to go back to the built-in default. Cancelling calls nothing.
fn capture_shortcut(
    parent: &gtk::Widget,
    label: &str,
    taken: Vec<(String, String)>,
    on_done: impl Fn(Option<Vec<String>>) + 'static,
) {
    let dialog = adw::AlertDialog::builder()
        .heading(format!("Shortcut for {label}"))
        .body(format!(
            "Press the new shortcut. Backspace clears it, Escape cancels.\n\n{RESERVED}"
        ))
        .close_response("cancel")
        .build();
    dialog.add_response("cancel", "Cancel");
    dialog.add_response("default", "Restore Default");

    let on_done = Rc::new(on_done);
    dialog.connect_response(None, {
        let on_done = on_done.clone();
        move |_, response| {
            if response == "default" {
                on_done(None);
            }
        }
    });

    // Capture phase: the responses are buttons, and one of them would otherwise answer Space or
    // Return before the chord ever reaches this.
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed({
        let dialog = dialog.downgrade();
        move |_, key, _, state| {
            let Some(dialog) = dialog.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let mods = state & gtk::accelerator_get_default_mod_mask();
            // Escape leaves; the dialog's own close response handles it. Tab, Return and Space
            // reach the responses instead of being captured, or Restore Default would be
            // mouse-only (DESIGN.md pre-flight 9). Unmodified, they are no loss as chords.
            let navigation = matches!(key, gdk::Key::Tab | gdk::Key::ISO_Left_Tab)
                || (mods.is_empty()
                    && matches!(
                        key,
                        gdk::Key::Escape | gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::space
                    ));
            if navigation {
                return glib::Propagation::Proceed;
            }
            if key == gdk::Key::BackSpace && mods.is_empty() {
                on_done(Some(Vec::new()));
                dialog.close();
                return glib::Propagation::Stop;
            }
            // Swallows the modifier presses on the way to the chord, so Ctrl alone shows nothing.
            if !gtk::accelerator_valid(key, mods) {
                return glib::Propagation::Stop;
            }
            let accel = gtk::accelerator_name(key, mods).to_string();
            if let Some((_, owner)) = taken.iter().find(|(a, _)| *a == accel) {
                let shown = accel_label(&accel).unwrap_or_else(|| accel.clone());
                dialog.set_body(&format!(
                    "{shown} is already used by {owner}. Press another shortcut.\n\n{RESERVED}"
                ));
                return glib::Propagation::Stop;
            }
            on_done(Some(vec![accel]));
            dialog.close();
            glib::Propagation::Stop
        }
    });
    dialog.add_controller(keys);
    dialog.present(Some(parent));
}

/// What a typed Go to File query ranks ([`with_history`], then the aliases), where its files and
/// its paths end, and where each file sits in the window's most-recent list.
type Typed = (Rc<Vec<String>>, usize, usize, Vec<Option<usize>>);

/// What an open dialog ranks, as the window handed it over and as the dialog has changed it since:
/// a rebind, a vault forgotten, the files handed over again. It holds no widget, so the closures
/// that share it make no cycle with the dialog.
struct Lists {
    recent: Vec<String>,
    mru: Vec<String>,
    files: RefCell<Files>,
    /// Built on the first keystroke and kept until the files are handed over again: each is a
    /// pass over every path in the vault.
    typed: RefCell<Option<Typed>>,
    /// Behind a cell because a rebind rewrites one row's accelerators without closing the dialog.
    commands: RefCell<Vec<Rc<Item>>>,
    /// Where in `commands` the listed ones are, which alone are ranked, with their text and their
    /// place among the recently run.
    shown: Vec<usize>,
    command_text: Vec<String>,
    command_recent: Vec<Option<usize>>,
    tags: Rc<Vec<String>>,
    /// Behind a cell because the trash button on a row rewrites the list without closing the
    /// dialog. Ranked against itself, so a typed query still breaks ties by how recently a vault
    /// was open.
    vaults: RefCell<Vec<String>>,
    vault_places: RefCell<Vec<Option<usize>>>,
    /// The tab bar's chords ([`Sources::taken`]).
    taken: Vec<(String, String)>,
    /// The chords bound twice, which the rows' accelerator buttons mark.
    clashes: Rc<RefCell<HashSet<String>>>,
}

impl Lists {
    fn new(
        recent: Vec<String>,
        mru: Vec<String>,
        files: Files,
        commands: Vec<Rc<Item>>,
        tags: Rc<Vec<String>>,
        vaults: Vec<String>,
        taken: Vec<(String, String)>,
    ) -> Self {
        let shown: Vec<usize> = commands
            .iter()
            .enumerate()
            .filter(|(_, c)| matches!(&***c, Item::Command { listed: true, .. }))
            .map(|(i, _)| i)
            .collect();
        let command_text = shown
            .iter()
            .map(|&i| commands[i].text().to_string())
            .collect();
        let command_recent = shown
            .iter()
            .map(|&i| match &*commands[i] {
                Item::Command { recent, .. } => *recent,
                _ => None,
            })
            .collect();
        Lists {
            recent,
            mru,
            files: RefCell::new(files),
            typed: RefCell::default(),
            clashes: Rc::new(RefCell::new(conflicts(&commands, &taken))),
            commands: RefCell::new(commands),
            shown,
            command_text,
            command_recent,
            tags,
            vault_places: RefCell::new(places(&vaults, &vaults)),
            vaults: RefCell::new(vaults),
            taken,
        }
    }

    /// The rows `query` finds in `mode`, best first, or `None` while Go to Symbol's list has not
    /// come yet.
    fn hits(&self, mode: Mode, query: &str) -> Option<Vec<Rc<Item>>> {
        let empty_query = query.trim().is_empty();
        Some(match mode {
            // No corpus and no matching until the user actually types: the dialog is up in the
            // time one indexed query takes, not the 11 s a full vault walk took.
            Mode::Files if empty_query => {
                let ignored = &self.files.borrow().ignored;
                self.recent
                    .iter()
                    .take(MAX_RESULTS)
                    .map(|rel| file_item(ignored, rel))
                    .collect()
            }
            Mode::Files => {
                let files = self.files.borrow();
                let mut typed = self.typed.borrow_mut();
                let (paths, real, named, used) = &*typed.get_or_insert_with(|| {
                    let history = with_history(&files.paths, files.real, &self.mru, &files.aliases);
                    let (mut paths, real) = history;
                    // Behind the paths, so a file leads an alias at the same score.
                    let named = paths.len();
                    if !files.aliases.is_empty() {
                        let mut all = (*paths).clone();
                        all.extend(files.aliases.iter().map(|(name, _)| name.clone()));
                        paths = Rc::new(all);
                    }
                    let used = places(&paths, &self.mru);
                    (paths, real, named, used)
                });
                let (real, named) = (*real, *named);
                rank(paths, used, query, Corpus::Paths)
                    .into_iter()
                    .map(|i| match i {
                        i if i < real => file_item(&files.ignored, &paths[i]),
                        i if i < named => Rc::new(Item::Missing(paths[i].clone())),
                        i => Rc::new(Item::Alias {
                            name: paths[i].clone(),
                            rel: files.aliases[i - named].1.clone(),
                        }),
                    })
                    .collect()
            }
            // Labels and tags are not paths, so they score better under the plain config.
            Mode::Commands => rank(
                &self.command_text,
                &self.command_recent,
                query,
                Corpus::Words,
            )
            .into_iter()
            .map(|i| self.commands.borrow()[self.shown[i]].clone())
            .collect(),
            Mode::Tags => rank(&self.tags, &[], query, Corpus::Words)
                .into_iter()
                .map(|i| Rc::new(Item::Tag(self.tags[i].clone())))
                .collect(),
            Mode::Symbols => {
                let held = self.files.borrow().symbols.clone();
                match held {
                    Some(symbols) if !empty_query => rank_symbols(&symbols, query),
                    Some(_) => Vec::new(),
                    None => return None,
                }
            }
            // The two ways of opening a vault that is *not* in the list end the rows, and are
            // never filtered out: one surface reaches every way of changing vault, and the
            // picker is never the empty status page even in a window on the only vault known.
            // One the query names leads instead, so Enter on "remote" opens it.
            Mode::Vaults => {
                let vaults = self.vaults.borrow();
                // Read on every refresh rather than captured, so a rebind made from one of
                // these rows redraws with the accelerator it was just given.
                let (mut hits, rest): (Vec<Rc<Item>>, Vec<Rc<Item>>) =
                    OPENERS
                        .iter()
                        .filter_map(|action| {
                            self.commands.borrow().iter().find(|c| {
                                matches!(&***c, Item::Command { action: a, .. } if a == action)
                            }).cloned()
                        })
                        .partition(|c| names_opener(query, c.text()));
                hits.extend(if empty_query {
                    vaults
                        .iter()
                        .take(MAX_RESULTS)
                        .map(|key| Rc::new(Item::Vault(key.clone())))
                        .collect::<Vec<_>>()
                } else {
                    rank(&vaults, &self.vault_places.borrow(), query, Corpus::Paths)
                        .into_iter()
                        .map(|i| Rc::new(Item::Vault(vaults[i].clone())))
                        .collect::<Vec<_>>()
                });
                hits.extend(rest);
                hits
            }
        })
    }

    /// Every chord in use with what holds it, but for `action`'s and those of the commands that
    /// may share one with it: the commands' first, then the tab bar's.
    fn taken_except(&self, action: &str) -> Vec<(String, String)> {
        let mut taken: Vec<(String, String)> = self
            .commands
            .borrow()
            .iter()
            .filter_map(|c| match &**c {
                Item::Command { action: a, .. } if a == action || actions::may_share(a, action) => {
                    None
                }
                Item::Command { label, accels, .. } => {
                    Some(accels.iter().map(|a| (a.clone(), label.clone())))
                }
                _ => None,
            })
            .flatten()
            .collect();
        taken.extend(self.taken.iter().cloned());
        taken
    }

    /// Put `accels` on the command at `index`, and find the chords bound twice again.
    fn rebound(&self, index: usize, accels: Vec<String>) {
        let rebound = match &*self.commands.borrow()[index] {
            Item::Command {
                action,
                label,
                recent,
                why,
                listed,
                ..
            } => Item::Command {
                action: action.clone(),
                label: label.clone(),
                accels,
                recent: *recent,
                why: why.clone(),
                listed: *listed,
            },
            _ => return,
        };
        self.commands.borrow_mut()[index] = Rc::new(rebound);
        *self.clashes.borrow_mut() = conflicts(&self.commands.borrow(), &self.taken);
    }

    /// Take `key` out of the recent vaults.
    fn forget_vault(&self, key: &str) {
        let mut vaults = self.vaults.borrow_mut();
        vaults.retain(|vault| vault != key);
        *self.vault_places.borrow_mut() = places(&vaults, &vaults);
    }

    /// Take the window's files as they are now; false where they are the ones held already.
    fn refill(&self, files: Files) -> bool {
        if *self.files.borrow() == files {
            return false;
        }
        *self.files.borrow_mut() = files;
        self.typed.borrow_mut().take();
        true
    }
}

/// Open `mode` with an empty entry; title and placeholder communicate the mode.
///
/// The returned handle refreshes files while the dialog remains open, reranking the query
/// and retaining selection when its row survives. Unchanged lists need no update.
/// `on_pick` is told whether Shift was held: Shift+Return or a Shift+click, which on a recent
/// vault opens it in place of the window's own.
pub fn present(
    parent: &impl IsA<gtk::Widget>,
    mode: Mode,
    sources: Sources,
    on_pick: impl Fn(&Item, bool) + 'static,
) -> Refill {
    let Sources {
        recent,
        mru,
        files,
        commands,
        tags,
        vaults,
        taken,
        on_rebind,
        on_symbols,
        on_forget,
    } = sources;
    let lists = Rc::new(Lists::new(
        recent,
        mru,
        files,
        commands.into_iter().map(Rc::new).collect(),
        tags,
        vaults,
        taken,
    ));

    let model = gio::ListStore::new::<glib::BoxedAnyObject>();
    // A `GtkListView` makes a widget for each of up to 200 rows whatever it shows, so the list
    // sees a screenful of them as the dialog opens and the rest once it has opened ([`grow`]).
    let slice = gtk::SliceListModel::new(Some(model.clone()), 0, SCREENFUL);
    let selection = gtk::SingleSelection::new(Some(slice.clone()));
    // The factory is set further down: its rows open the rebind dialog, which needs the dialog
    // this function has not built yet.
    let list = gtk::ListView::new(Some(selection.clone()), None::<gtk::SignalListItemFactory>);
    list.set_single_click_activate(true);
    // The class the sidebar's file rows use: inset rounded pills, 6 px apart from the list edge.
    list.add_css_class("navigation-sidebar");
    // 6 more, so a pill sits 12 px in and lines up with the entry above it.
    let scroller = gtk::ScrolledWindow::builder()
        .vexpand(true)
        .margin_start(6)
        .margin_end(6)
        .margin_bottom(6)
        .child(&list)
        .build();
    crate::widgets::smooth_wheel(&scroller);

    // DESIGN.md: an empty result set is an AdwStatusPage, not a blank list. `.compact` keeps it
    // inside a 560x420 dialog.
    let empty = status_page(
        "system-search-symbolic",
        "No Results",
        "Try a different search.",
    );
    let stack = gtk::Stack::builder().vexpand(true).build();
    stack.add_named(&scroller, Some("list"));
    stack.add_named(&empty, Some("empty"));

    let entry = gtk::SearchEntry::builder()
        .placeholder_text(mode.placeholder())
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(12)
        .margin_end(12)
        .build();

    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&entry);
    content.append(&stack);

    // A dialog's close affordance belongs in a header bar, and the header is also where the mode
    // name goes: `AdwHeaderBar` inside an `AdwDialog` shows the dialog's own title.
    let close = gtk::Button::builder()
        .icon_name("window-close-symbolic")
        .tooltip_text("Close")
        .css_classes(["flat"])
        .build();
    let header = adw::HeaderBar::builder()
        .show_end_title_buttons(false)
        .build();
    header.pack_end(&close);
    let toolbar = adw::ToolbarView::builder().content(&content).build();
    toolbar.add_top_bar(&header);

    let dialog = adw::Dialog::builder()
        .title(mode.title())
        .content_width(SIZE.0)
        .content_height(SIZE.1)
        .child(&toolbar)
        .build();

    // Every list item the factory set up, whose row `show` draws again.
    let drawn: Rc<RefCell<Vec<glib::WeakRef<gtk::ListItem>>>> = Rc::default();
    // A query's rows into the list, the first highlighted, or the empty page; how many there are.
    // A `GtkListView` makes a widget anew for each object it is handed, at about 0.7 ms each, so
    // the objects listed take the first rows and are drawn again where they are, only the rows
    // past them are spliced in or out, and of those added past a screenful the list is handed the
    // rest a screenful a frame ([`grow`]), as the Search pane does (`Search::put`).
    let show = {
        let (model, slice, selection) = (model.clone(), slice.clone(), selection.clone());
        // Weak: the rows' rebind and forget buttons hold this, and the list holds them.
        let (list, stack, drawn) = (list.downgrade(), stack.clone(), drawn.clone());
        move |hits: Vec<Rc<Item>>| {
            let Some(list) = list.upgrade() else {
                return 0;
            };
            let (found, listed) = (hits.len(), model.n_items());
            let kept = listed.min(found as u32);
            let mut hits = hits.into_iter();
            for (i, hit) in (0..kept).zip(hits.by_ref()) {
                if let Some(object) = model.item(i).and_downcast::<glib::BoxedAnyObject>() {
                    object.replace(hit);
                }
            }
            let added: Vec<glib::BoxedAnyObject> = hits.map(glib::BoxedAnyObject::new).collect();
            // A slice still growing, or waiting for the dialog to open, hands these over anyway.
            let pace = added.len() as u32 > SCREENFUL && slice.size() == u32::MAX;
            if pace {
                slice.set_size(kept.max(SCREENFUL));
            }
            model.splice(kept, listed - kept, &added);
            if let Some(factory) = list.factory() {
                drawn.borrow_mut().retain(|item| {
                    let Some(item) = item.upgrade() else {
                        return false;
                    };
                    factory.emit_by_name::<()>("bind", &[&item]);
                    true
                });
            }
            if pace {
                grow(&list, &slice);
            }
            if found > 0 {
                selection.set_selected(0);
            }
            stack.set_visible_child_name(if found == 0 { "empty" } else { "list" });
            found
        }
    };

    let refresh = Rc::new({
        let (empty, lists) = (empty.clone(), lists.clone());
        move |raw: &str| {
            let t0 = Instant::now();
            let (mode, query) = parse_query(raw, mode);
            let empty_query = query.trim().is_empty();
            // A bare `@` has nothing to look for yet, which is not a search that found nothing.
            let (title, body) = match mode {
                Mode::Symbols if empty_query => {
                    ("Go to Symbol", "Type a name to find where it is declared.")
                }
                _ => ("No Results", "Try a different search."),
            };
            empty.set_title(title);
            empty.set_description(Some(body));
            let hits = match lists.hits(mode, query) {
                Some(hits) => hits,
                // Read the first time `@` is typed in the window, off the main loop and on the
                // host for a remote vault: the refill that hands it over ranks the query typed
                // by then.
                None => {
                    on_symbols();
                    if !empty_query {
                        return;
                    }
                    Vec::new()
                }
            };

            let t1 = Instant::now();
            let hits = show(hits);
            tracing::debug!(
                query = raw,
                hits,
                ms = t0.elapsed().as_secs_f64() * 1e3,
                show_ms = t1.elapsed().as_secs_f64() * 1e3,
                "palette query"
            );
        }
    });

    // Clicking an accelerator asks for the new chord, applies it and redraws the list in place.
    // The selection is put back afterwards, so rebinding several commands in a row keeps its place.
    let rebind: Rc<dyn Fn(&str)> = Rc::new({
        let (lists, refresh) = (lists.clone(), refresh.clone());
        let (entry, selection) = (entry.clone(), selection.clone());
        let dialog = dialog.downgrade();
        let on_rebind = Rc::new(on_rebind);
        move |action: &str| {
            let Some(dialog) = dialog.upgrade() else {
                return;
            };
            let Some(index) = lists.commands.borrow().iter().position(|c| match &**c {
                Item::Command { action: a, .. } => a == action,
                _ => false,
            }) else {
                return;
            };
            let label = lists.commands.borrow()[index].text().to_string();
            let taken = lists.taken_except(action);
            capture_shortcut(dialog.upcast_ref::<gtk::Widget>(), &label, taken, {
                let (lists, refresh) = (lists.clone(), refresh.clone());
                let (entry, selection, on_rebind) =
                    (entry.clone(), selection.clone(), on_rebind.clone());
                let action = action.to_string();
                move |chosen| {
                    lists.rebound(index, on_rebind(&action, chosen));
                    let selected = selection.selected();
                    refresh(&entry.text());
                    if selected < selection.n_items() {
                        selection.set_selected(selected);
                    }
                }
            });
        }
    });
    // Forgetting a vault redraws the list in place: the entry goes, the rows below it move up and
    // the highlight stays where it was, the same way a rebind redraws its row. With the last vault
    // gone the two openers are what is left, which is the list's empty state — see `Mode::Vaults`
    // in [`Lists::hits`], where they are appended on every refresh and never filtered out.
    let forget: Rc<dyn Fn(&str)> = Rc::new({
        let (lists, refresh) = (lists.clone(), refresh.clone());
        let (entry, selection) = (entry.clone(), selection.clone());
        move |key: &str| {
            let (lists, refresh) = (lists.clone(), refresh.clone());
            let (entry, selection, gone) = (entry.clone(), selection.clone(), key.to_string());
            let removed = move || {
                lists.forget_vault(&gone);
                let selected = selection.selected();
                refresh(&entry.text());
                if selected < selection.n_items() {
                    selection.set_selected(selected);
                }
                // A click on the trash button leaves the keyboard on its row, and the entry is
                // what drives the list.
                entry.grab_focus();
            };
            on_forget(key, Box::new(removed));
        }
    });
    // Delete on a highlighted Open Recent row does what its trash button does — but only where
    // the key is free: in a text entry Delete takes the selection or the character after the
    // caret, so it is the list's only when there is neither to take.
    let forget_row: Rc<dyn Fn(&gtk::SearchEntry) -> glib::Propagation> = Rc::new({
        let (forget, selection) = (forget.clone(), selection.clone());
        move |entry: &gtk::SearchEntry| {
            let text = entry.text();
            if entry.selection_bounds().is_some()
                || (entry.position() as usize) < text.chars().count()
            {
                return glib::Propagation::Proceed;
            }
            let Some(boxed) = selection
                .selected_item()
                .and_downcast::<glib::BoxedAnyObject>()
            else {
                return glib::Propagation::Proceed;
            };
            let item: Rc<Item> = boxed.borrow::<Rc<Item>>().clone();
            let Item::Vault(key) = &*item else {
                return glib::Propagation::Proceed;
            };
            forget(key);
            glib::Propagation::Stop
        }
    });
    list.set_factory(Some(&row_factory(
        rebind,
        forget,
        lists.clashes.clone(),
        drawn,
    )));

    refresh("");
    glib::timeout_add_local_once(GROW_AFTER, {
        let (list, slice) = (list.downgrade(), slice.clone());
        move || {
            if let Some(list) = list.upgrade() {
                grow(&list, &slice);
            }
        }
    });

    // Dropped with the dialog, so a late timeout cannot touch a closed window.
    let debounce = Rc::new(Debounce::new(DEBOUNCE));
    // What the list is already showing, so a `search-changed` that carries no new text cannot put
    // the selection back on row 0 under the user's fingers.
    let shown = Rc::new(RefCell::new(String::new()));
    entry.connect_search_changed({
        let (refresh, debounce, shown) = (refresh.clone(), debounce.clone(), shown.clone());
        let (weak_dialog, weak_list) = (dialog.downgrade(), list.downgrade());
        move |e| {
            let query = e.text().to_string();
            if *shown.borrow() == query {
                return;
            }
            *shown.borrow_mut() = query.clone();
            // The chrome tracks a typed `>` or `#` immediately; only the matching waits.
            let typed = parse_query(&query, mode).0;
            e.set_placeholder_text(Some(typed.placeholder()));
            if let Some(dialog) = weak_dialog.upgrade() {
                dialog.set_title(typed.title());
            }
            debounce.call({
                let (refresh, list) = (refresh.clone(), weak_list.clone());
                // A changed query shows its first row, the one Enter picks, wherever the list was
                // scrolled: its rows are drawn into the ones listed, which keep their place.
                move || {
                    refresh(&query);
                    if let Some(list) = list.upgrade()
                        && list.model().is_some_and(|rows| rows.n_items() > 0)
                    {
                        list.scroll_to(0, gtk::ListScrollFlags::NONE, None);
                    }
                }
            });
        }
    });
    dialog.connect_closed({
        let debounce = debounce.clone();
        move |_| debounce.cancel()
    });
    let refill: Refill = Box::new({
        let (lists, refresh) = (lists.clone(), Rc::downgrade(&refresh));
        let (entry, selection) = (entry.downgrade(), selection.downgrade());
        let (model, slice) = (model.clone(), slice.clone());
        move |new: Files| {
            if !lists.refill(new) {
                return;
            }
            let (Some(refresh), Some(entry), Some(selection)) =
                (refresh.upgrade(), entry.upgrade(), selection.upgrade())
            else {
                return;
            };
            let raw = entry.text();
            if !matches!(parse_query(&raw, mode).0, Mode::Files | Mode::Symbols) {
                return;
            }
            let kept = text_at(&selection, selection.selected());
            refresh(&raw);
            if let Some(kept) = kept
                && let Some(at) =
                    (0..model.n_items()).find(|&at| text_at(&model, at).as_ref() == Some(&kept))
            {
                slice.set_size(slice.size().max(at + 1));
                selection.set_selected(at);
            }
        }
    });

    let on_pick = Rc::new(on_pick);
    let pick = {
        // Weak dialog: this closure hangs off widgets inside it, and a strong capture is the cycle
        // that kept every palette ever opened alive, each with its own copy of the note list.
        let (dialog, selection, on_pick) = (dialog.downgrade(), selection.clone(), on_pick.clone());
        move |shift: bool| {
            let Some(dialog) = dialog.upgrade() else {
                return;
            };
            if let Some(boxed) = selection
                .selected_item()
                .and_downcast::<glib::BoxedAnyObject>()
            {
                let item: Rc<Item> = boxed.borrow::<Rc<Item>>().clone();
                dialog.close();
                on_pick(&item, shift);
            }
        }
    };
    close.connect_clicked({
        let dialog = dialog.downgrade();
        move |_| {
            if let Some(dialog) = dialog.upgrade() {
                dialog.close();
            }
        }
    });
    // GtkText activates on a bare Return only, so Shift+Return is the key controller's below.
    entry.connect_activate({
        let pick = pick.clone();
        move |_| pick(false)
    });
    // The click is GtkListView's own, so Shift is read off the keyboard.
    list.connect_activate({
        let pick = pick.clone();
        move |list, _| {
            let keyboard = list.display().default_seat().and_then(|s| s.keyboard());
            pick(
                keyboard
                    .is_some_and(|k| k.modifier_state().contains(gdk::ModifierType::SHIFT_MASK)),
            )
        }
    });

    // `GtkSearchEntry` eats the first Escape to clear its own text, so Escape has to be caught on
    // the way down to it instead of on the way back up.
    let escape = gtk::EventControllerKey::new();
    escape.set_propagation_phase(gtk::PropagationPhase::Capture);
    escape.connect_key_pressed({
        let dialog = dialog.downgrade();
        move |_, key, _, _| {
            if key != gdk::Key::Escape {
                return glib::Propagation::Proceed;
            }
            if let Some(dialog) = dialog.upgrade() {
                dialog.close();
            }
            glib::Propagation::Stop
        }
    });
    dialog.add_controller(escape);

    // A list key moves the highlight, a row not handed to the list yet ([`grow`]) handed over with
    // the rows above it.
    let walk = Rc::new(move |key: gdk::Key| {
        let Some(to) = step(key, selection.selected(), model.n_items()) else {
            return glib::Propagation::Proceed;
        };
        if to >= slice.size() {
            slice.set_size(to + 1);
        }
        selection.set_selected(to);
        list.scroll_to(to, gtk::ListScrollFlags::NONE, None);
        glib::Propagation::Stop
    });

    // Keys the entry's text binds are caught on the way down as well, each where the text has no
    // use for it: Delete forgets the recent vault under the highlight while there is nothing to
    // delete, and Home and End go to the list's ends while the entry is empty.
    let taken = gtk::EventControllerKey::new();
    taken.set_propagation_phase(gtk::PropagationPhase::Capture);
    taken.connect_key_pressed({
        let (entry, walk) = (entry.clone(), walk.clone());
        move |_, key, _, _| match key {
            gdk::Key::Delete | gdk::Key::KP_Delete => forget_row(&entry),
            gdk::Key::Home | gdk::Key::KP_Home | gdk::Key::End | gdk::Key::KP_End
                if entry.text().is_empty() =>
            {
                walk(key)
            }
            _ => glib::Propagation::Proceed,
        }
    });
    entry.add_controller(taken);

    // The list is driven from the entry, which keeps the focus: the arrows and a page move the
    // highlight and Shift+Return picks.
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(move |_, key, _, state| {
        if matches!(
            key,
            gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter
        ) && state.contains(gdk::ModifierType::SHIFT_MASK)
        {
            pick(true);
            return glib::Propagation::Stop;
        }
        walk(key)
    });
    entry.add_controller(keys);

    dialog.present(Some(parent));
    crate::dialogs::close_on_outside_press(&dialog);
    entry.grab_focus();
    refill
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_keys_step_a_row_a_page_and_to_the_ends() {
        assert_eq!(step(gdk::Key::Down, 0, 25), Some(1));
        assert_eq!(step(gdk::Key::Up, 0, 25), Some(0));
        assert_eq!(step(gdk::Key::Page_Down, 0, 25), Some(10));
        assert_eq!(step(gdk::Key::Page_Down, 20, 25), Some(24));
        assert_eq!(step(gdk::Key::Page_Up, 3, 25), Some(0));
        assert_eq!(step(gdk::Key::End, 0, 25), Some(24));
        assert_eq!(step(gdk::Key::KP_Home, 24, 25), Some(0));
        // Every other key belongs to the entry, and an empty list has nothing to move.
        assert_eq!(step(gdk::Key::a, 0, 25), None);
        assert_eq!(step(gdk::Key::Down, 0, 0), None);
    }

    #[test]
    fn the_dialog_narrows_only_where_the_window_has_no_room() {
        assert_eq!(size_in(1100, 760), SIZE);
        assert_eq!(size_in(600, 440), (540, 400));
    }

    #[test]
    fn a_query_naming_an_opener_puts_it_first() {
        assert!(names_opener("remote", "Open Remote…"));
        assert!(names_opener("open loc", "Open Local…"));
        assert!(!names_opener("remote", "Open Local…"));
        assert!(!names_opener("", "Open Local…"));
    }

    #[test]
    fn parse_query_reads_only_the_leading_character() {
        let files = |raw| parse_query(raw, Mode::Files);
        assert_eq!(files(""), (Mode::Files, ""));
        assert_eq!(files("deep"), (Mode::Files, "deep"));
        assert_eq!(files(">"), (Mode::Commands, ""));
        assert_eq!(files(">save"), (Mode::Commands, "save"));
        assert_eq!(files("#"), (Mode::Tags, ""));
        assert_eq!(files("#area"), (Mode::Tags, "area"));
        assert_eq!(files("@Index::open"), (Mode::Symbols, "Index::open"));
        // A `>` or `#` further in is part of the file search, not a mode switch.
        assert_eq!(files("notes > misc"), (Mode::Files, "notes > misc"));
        assert_eq!(files("a#b"), (Mode::Files, "a#b"));
    }

    #[test]
    fn parse_query_stays_in_the_mode_it_opened_in() {
        // Nothing is seeded into the entry, so an unprefixed query keeps the caller's mode.
        assert_eq!(parse_query("", Mode::Commands), (Mode::Commands, ""));
        assert_eq!(
            parse_query("save", Mode::Commands),
            (Mode::Commands, "save")
        );
        assert_eq!(parse_query("area", Mode::Tags), (Mode::Tags, "area"));
        // A prefix still switches, whichever mode it started in.
        assert_eq!(parse_query("#area", Mode::Commands), (Mode::Tags, "area"));
        assert_eq!(parse_query(">save", Mode::Tags), (Mode::Commands, "save"));
    }

    /// The rules themselves are `accent_core::fuzzy`'s and tested there; what this wrapper adds
    /// is the cap.
    #[test]
    fn rank_stops_at_the_cap() {
        let corpus: Vec<String> = (0..MAX_RESULTS + 5)
            .map(|n| format!("note{n}.md"))
            .collect();
        assert_eq!(rank(&corpus, &[], "note", Corpus::Paths).len(), MAX_RESULTS);
        assert_eq!(
            rank(&corpus, &[], "zzzz", Corpus::Paths),
            Vec::<usize>::new()
        );
    }

    /// Names match as Go to File's paths do, a subsequence included; the index's order stands
    /// where they score alike; a type in the query keeps to its declarations.
    #[test]
    fn symbols_rank_by_their_names() {
        let symbol = |name: &str, container: Option<&str>| SymbolName {
            name: name.to_string(),
            kind: accent_api::SymbolKind::Function,
            container: container.map(str::to_string),
            rel_path: "a.rs".to_string(),
            line: 1,
            end_line: 1,
        };
        // In the index's order: the shorter name first.
        let held = [
            symbol("open", Some("Index")),
            symbol("open", None),
            symbol("reopen", Some("Index")),
            symbol("open_at", Some("Index")),
            symbol("find_symbols", Some("Index")),
        ];
        let names = |query| -> Vec<String> {
            rank_symbols(&held, query)
                .iter()
                .map(|item| match &**item {
                    Item::Symbol(SymbolName {
                        container: Some(c),
                        name,
                        ..
                    }) => format!("{c}::{name}"),
                    item => item.text().to_string(),
                })
                .collect()
        };
        assert_eq!(names("fsym"), ["Index::find_symbols"]);
        assert_eq!(
            names("open"),
            ["Index::open", "open", "Index::open_at", "Index::reopen"]
        );
        assert_eq!(
            names("Index::open"),
            ["Index::open", "Index::open_at", "Index::reopen"]
        );
        assert_eq!(names("index.opat"), ["Index::open_at"]);
        // A type alone lists its declarations, in the index's order.
        assert_eq!(names("Index::").len(), 4);
    }

    /// A note in an ignored folder joins the files once, behind them, so the indexed one of two
    /// paths that score alike leads whatever their order by name.
    #[test]
    fn an_ignored_note_ranks_behind_an_indexed_file() {
        let mut files = vec!["y/Deep Note.md".to_string()];
        let ignored = with_ignored(
            &mut files,
            vec!["x/Deep Note.md".to_string(), "y/Deep Note.md".to_string()],
        );
        assert_eq!(files, ["y/Deep Note.md", "x/Deep Note.md"]);
        assert_eq!(ignored, HashSet::from(["x/Deep Note.md".to_string()]));
        assert_eq!(rank(&files, &[], "Deep Note", Corpus::Paths), [0, 1]);
    }

    #[test]
    fn with_history_adds_what_the_index_does_not_hold_once() {
        let strings = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // Two files, then a note a link names that is not written yet.
        let files = Rc::new(strings(&["a.md", "b.pdf", "later.md"]));
        let opened = strings(&["build/main.pdf", "a.md", "/tmp/outside.txt", "later.md"]);
        let (corpus, real) = with_history(&files, 2, &opened, &[]);
        // The build output and the note written since join the files, the note leaving the
        // missing ones; the file from outside the vault is no path in it.
        assert_eq!(
            *corpus,
            strings(&["a.md", "b.pdf", "build/main.pdf", "later.md"])
        );
        assert_eq!(real, 4);
        // Nothing new: the shared list itself, not a copy.
        let held = strings(&["b.pdf", "/tmp/outside.txt"]);
        let (same, real) = with_history(&files, 2, &held, &[]);
        assert!(Rc::ptr_eq(&same, &files));
        assert_eq!(real, 2);
        // A second path to a file the window opened is the alias row Go to File has already.
        let aliases = [("short.md".to_string(), "a.md".to_string())];
        let (same, _) = with_history(&files, 2, &strings(&["short.md"]), &aliases);
        assert!(Rc::ptr_eq(&same, &files));
    }

    fn command(action: &str, accels: &[&str]) -> Rc<Item> {
        Rc::new(Item::Command {
            action: action.to_string(),
            label: action.to_string(),
            accels: accels.iter().map(|a| a.to_string()).collect(),
            recent: None,
            why: None,
            listed: true,
        })
    }

    #[test]
    fn conflicts_finds_accelerators_bound_twice() {
        let items = vec![
            command("win.save", &["<Control>s"]),
            command("win.find", &["<Control>f", "<Control>s"]),
            command("win.about", &[]),
            Rc::new(Item::File("a.md".to_string())),
        ];
        let twice = conflicts(&items, &[]);
        assert_eq!(twice.len(), 1);
        assert!(twice.contains("<Control>s"));
        // A chord only one command claims is not a conflict, and neither is being unbound.
        assert!(!twice.contains("<Control>f"));
        // Presentation gives up F5 to Continue while a session runs, so the two may share it;
        // two of the session's controls may not.
        let mut shared = vec![
            command("win.present", &["F5"]),
            command("win.debug-continue", &["F5"]),
        ];
        assert!(conflicts(&shared, &[]).is_empty());
        shared.push(command("win.debug-pause", &["F5"]));
        assert!(conflicts(&shared, &[]).contains("F5"));
        // A chord the tab bar keeps is a clash for the one command holding it.
        let tabs = [("<Control>f".to_string(), "Tab bar".to_string())];
        assert!(conflicts(&items, &tabs).contains("<Control>f"));
    }

    #[test]
    fn hits_rank_each_list_and_wait_for_symbols() {
        let strings = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let lists = Lists::new(
            strings(&["b.md", "a.md"]),
            Vec::new(),
            Files {
                paths: Rc::new(strings(&["a.md", "b.md", "later.md"])),
                real: 2,
                ..Files::default()
            },
            vec![
                command("win.find", &[]),
                command("app.open-local", &[]),
                command("app.open-remote", &[]),
            ],
            Rc::new(strings(&["topic"])),
            strings(&["/v/one", "/v/two"]),
            Vec::new(),
        );
        let texts = |mode, query| {
            let hits = lists.hits(mode, query)?;
            Some(
                hits.iter()
                    .map(|h| h.text().to_string())
                    .collect::<Vec<_>>(),
            )
        };
        // Go to File browses the recent list as it is, and a query ranks the files and the notes
        // a link names after them.
        assert_eq!(texts(Mode::Files, "").unwrap(), ["b.md", "a.md"]);
        assert_eq!(texts(Mode::Files, "later").unwrap(), ["later.md"]);
        assert_eq!(texts(Mode::Commands, "find").unwrap(), ["win.find"]);
        assert_eq!(texts(Mode::Tags, "top").unwrap(), ["topic"]);
        // The openers end Open Recent's rows.
        assert_eq!(
            texts(Mode::Vaults, "").unwrap(),
            ["/v/one", "/v/two", "app.open-local", "app.open-remote"]
        );
        // Go to Symbol has nothing to rank until its list comes.
        assert_eq!(texts(Mode::Symbols, "main"), None);
    }
}

//! A note's blocks of code coloured as the language they name, ```` ```python ```` and
//! `#+begin_src python` alike, in a code tab's colours: GtkSourceView highlights a block's code in
//! a buffer of that language that is never shown, and every tag it puts there lends its look to a
//! tag of the note's over the same characters. A note has no GtkSourceView language of its own
//! (DESIGN.md, Editor), so where a block starts and ends is the core's reading of the note
//! ([`accent_core::note::Syntax::code_blocks`]), as for the rest of its styling.
//!
//! A block is highlighted again only when its code changes, the runs being kept by its language and
//! its code, [`SLICE`] lines at a time, and a pass highlights for [`BUDGET`] at most, the blocks
//! nearest the caret first: the rest are highlighted in idle time ([`turn`]), each slice coloured
//! where the pass found it once it is done, unless the note has changed since, which leaves them
//! to the pass that change brings. A block still waiting keeps the colours it had. A block left
//! highlighted in part keeps its hidden buffer, so one of its language highlighted meanwhile takes
//! another, whose tags are looks of their own. A theme change copies the looks again, GtkSourceView
//! restyling its own tags in place. The native preview colours its code blocks with the same runs
//! and tags (`preview/code.rs`).

use crate::highlight::Offsets;
use accent_core::markdown::CodeBlock;
#[cfg(feature = "bench")]
use accent_core::note::Syntax;
use gtk::glib;
use gtk::prelude::*;
use sourceview5::prelude::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// How many blocks' runs are kept before they are all dropped and read again as needed.
const KEPT: usize = 512;
/// How long a pass, or a turn of the idle job after it, spends highlighting blocks: half a frame.
pub const BUDGET: Duration = Duration::from_millis(8);
/// How many lines of a block GtkSourceView highlights before the budget is looked at again.
const SLICE: usize = 32;
/// How many characters of a block's code a turn colours before the budget is looked at again.
const COLOUR: i32 = 4 * 1024;
/// How long a block highlighted in part may be left before it is taken to be wanted no more, its
/// code changed or its note closed, and its hidden buffer is freed.
const FORGOTTEN: Duration = Duration::from_secs(1);

/// A block's runs: a range of its code, in characters, and the note tag that colours it.
pub type Runs = Rc<Vec<(Range<i32>, String)>>;

#[derive(Default)]
struct State {
    /// The hidden buffers free to highlight a block's code in, by language: one, or more where
    /// blocks of it were highlighted in part at once. None is ever dropped, the looks copied from
    /// its tags following the theme with it.
    hidden: HashMap<String, Vec<sourceview5::Buffer>>,
    /// Each note tag's name and the hidden buffer's tag whose look it copies.
    looks: Vec<(String, gtk::TextTag)>,
    /// A block's runs, by its language and a hash of its code.
    runs: HashMap<(String, u64), Runs>,
    /// The blocks highlighted in part, the one taken up last at the end: each keeps its hidden
    /// buffer until it is done, so the blocks highlighted meanwhile take another.
    parts: Vec<Part>,
    /// The language each name a block gave stands for, `None` for one GtkSourceView has not.
    languages: HashMap<String, Option<sourceview5::Language>>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

/// A block's code highlighted in part: its first `bytes` in `buffer`, which holds those alone so
/// GtkSourceView has nothing more to read in idle time of its own, the runs read off them, and
/// when it was last taken up.
struct Part {
    key: (String, u64),
    buffer: sourceview5::Buffer,
    runs: Runs,
    bytes: usize,
    touched: Instant,
}

/// How far a block's code is highlighted: all of it, or as far as the characters given, whose
/// runs these are.
enum Highlit {
    All(Runs),
    Part(Runs, i32),
}

/// A block a pass left to idle time: its language, its code and how many characters that is, each
/// range of the code's characters as the block holds them with where that range starts in the
/// buffer (one range but in a quote, whose `>` markers break it up), and how much of its code is
/// highlighted and how much coloured.
pub struct Block {
    language: sourceview5::Language,
    code: String,
    chars: i32,
    pieces: Vec<(Range<i32>, i32)>,
    highlit: i32,
    coloured: i32,
}

/// What a pass wants of a note's code tags: each with the ranges it wants, where the blocks left
/// to idle time are (each keeping its colours there until it is coloured), and those blocks, the
/// nearest the caret last.
pub struct Wanted {
    pub tags: Vec<(gtk::TextTag, Vec<Range<i32>>)>,
    pub keep: Vec<Range<i32>>,
    pub later: Vec<Block>,
}

/// What `blocks` of `text`, whose characters `offsets` counts, want of `buffer`'s code tags: the
/// runs kept and the ones highlighted for [`BUDGET`], the blocks nearest the caret first, and
/// the rest of each left to [`turn`].
pub fn wanted(
    buffer: &sourceview5::Buffer,
    text: &str,
    offsets: &Offsets,
    blocks: &[CodeBlock],
) -> Wanted {
    let caret = buffer.iter_at_mark(&buffer.get_insert()).offset();
    let mut nearest: Vec<&CodeBlock> = blocks.iter().collect();
    nearest.sort_by_key(|b| {
        b.code
            .first()
            .map(|r| (offsets.char_of(r.start) - caret).abs())
    });
    let until = Instant::now() + BUDGET;
    let (mut keep, mut later) = (Vec::new(), Vec::new());
    let mut wanted: HashMap<String, Vec<Range<i32>>> = HashMap::new();
    for block in nearest {
        let Some(language) = language(&block.lang) else {
            continue;
        };
        let code: String = block.code.iter().map(|r| &text[r.clone()]).collect();
        let pieces = pieces(block, offsets);
        let chars = pieces.last().map_or(0, |(piece, _)| piece.end);
        let (runs, done) = match highlight(&language, &code, Some(until)) {
            Highlit::All(runs) => (runs, chars),
            Highlit::Part(runs, done) => (runs, done),
        };
        place(&runs, &pieces, |name, range| {
            wanted.entry(name.to_string()).or_default().push(range);
        });
        if done < chars {
            keep.extend(span(&pieces, done..chars));
            later.push(Block {
                language,
                code,
                chars,
                pieces,
                highlit: done,
                coloured: done,
            });
        }
    }
    // Taken from the end, so the nearest goes first.
    later.reverse();
    Wanted {
        tags: tags(&buffer.tag_table(), wanted),
        keep: crate::highlight::merged(keep),
        later,
    }
}

/// The ranges of `block`'s code in characters as its ranges of `offsets`' text hold them, each
/// with where it starts in the buffer.
fn pieces(block: &CodeBlock, offsets: &Offsets) -> Vec<(Range<i32>, i32)> {
    let mut at = 0;
    (block.code.iter())
        .map(|r| {
            let chars = offsets.char_of(r.end) - offsets.char_of(r.start);
            at += chars;
            (at - chars..at, offsets.char_of(r.start))
        })
        .collect()
}

/// The buffer's ranges that the characters `code` of a block made of `pieces` lie at.
fn span(pieces: &[(Range<i32>, i32)], code: Range<i32>) -> impl Iterator<Item = Range<i32>> + '_ {
    pieces.iter().filter_map(move |(piece, start)| {
        let (from, to) = (code.start.max(piece.start), code.end.min(piece.end));
        (from < to).then(|| start + from - piece.start..start + to - piece.start)
    })
}

/// Call `put` with each of `runs`' tag names and the buffer's range it covers in a block made of
/// `pieces`.
fn place(
    runs: &[(Range<i32>, String)],
    pieces: &[(Range<i32>, i32)],
    mut put: impl FnMut(&str, Range<i32>),
) {
    for (run, name) in runs {
        span(pieces, run.clone()).for_each(|range| put(name, range));
    }
}

/// `table`'s code tags, each with the ranges `wanted` gives its name, sorted and apart: every
/// look's tag the table has, so that one wanted nowhere is taken off, and one made for a look
/// wanted for the first time.
fn tags(
    table: &gtk::TextTagTable,
    mut wanted: HashMap<String, Vec<Range<i32>>>,
) -> Vec<(gtk::TextTag, Vec<Range<i32>>)> {
    STATE.with_borrow(|state| {
        let mut tags = Vec::new();
        for (name, look) in &state.looks {
            let want = wanted.remove(name).unwrap_or_default();
            let tag = match table.lookup(name) {
                Some(tag) => tag,
                None if want.is_empty() => continue,
                None => made(table, name, look),
            };
            tags.push((tag, crate::highlight::merged(want)));
        }
        tags
    })
}

/// Highlight `blocks`, the next last, until `until`, and colour in `buffer` what of each is
/// highlighted, [`COLOUR`] characters at a time and what an earlier turn highlighted first: only
/// highlighted once the buffer has changed since the pass that found them (`moved`), which leaves
/// them to the pass that change brings. Whether any are left.
pub fn turn(
    buffer: &sourceview5::Buffer,
    blocks: &mut Vec<Block>,
    moved: bool,
    until: Instant,
) -> bool {
    while Instant::now() < until
        && let Some(block) = blocks.last_mut()
    {
        // Behind, it is only asked how far it is.
        let ask = match block.coloured < block.highlit {
            true => Instant::now(),
            false => until,
        };
        let (runs, done) = match highlight(&block.language, &block.code, Some(ask)) {
            Highlit::All(runs) => (runs, block.chars),
            Highlit::Part(runs, done) => (runs, done),
        };
        block.highlit = done;
        if moved {
            block.coloured = done;
        }
        while block.coloured < done && Instant::now() < until {
            let to = (block.coloured + COLOUR).min(done);
            colour(buffer, &runs, &block.pieces, block.coloured..to);
            block.coloured = to;
        }
        if block.coloured == block.chars {
            blocks.pop();
        }
    }
    !blocks.is_empty()
}

/// Bring `buffer`'s code tags to `runs` over the characters `code` of a block made of `pieces`.
fn colour(
    buffer: &sourceview5::Buffer,
    runs: &[(Range<i32>, String)],
    pieces: &[(Range<i32>, i32)],
    code: Range<i32>,
) {
    let first = runs.partition_point(|(run, _)| run.end <= code.start);
    let mut wanted: HashMap<String, Vec<Range<i32>>> = HashMap::new();
    for (run, name) in runs[first..]
        .iter()
        .take_while(|(run, _)| run.start < code.end)
    {
        let run = run.start.max(code.start)..run.end.min(code.end);
        span(pieces, run).for_each(|range| wanted.entry(name.clone()).or_default().push(range));
    }
    let tags = tags(&buffer.tag_table(), wanted);
    for range in span(pieces, code) {
        crate::highlight::sync_in(buffer, &tags, &[], range);
    }
}

/// How many code tags lie anywhere other than where colouring every block of `buffer`, a note in
/// `syntax`, at once puts them, for `ACCENT_BENCH_STYLE=blocks:`.
#[cfg(feature = "bench")]
pub fn mismatches(buffer: &sourceview5::Buffer, syntax: Syntax) -> usize {
    let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), true);
    let offsets = Offsets::new(&text);
    let mut wanted: HashMap<String, Vec<Range<i32>>> = HashMap::new();
    for block in syntax.code_blocks(&text) {
        let Some(language) = language(&block.lang) else {
            continue;
        };
        let code: String = block.code.iter().map(|r| &text[r.clone()]).collect();
        let runs = runs(&language, &code, true).unwrap_or_default();
        place(&runs, &pieces(&block, &offsets), |name, range| {
            wanted.entry(name.to_string()).or_default().push(range);
        });
    }
    let table = buffer.tag_table();
    looks()
        .iter()
        .filter(|name| {
            let have = table
                .lookup(name)
                .map(|tag| crate::highlight::runs(buffer, &tag))
                .unwrap_or_default();
            crate::highlight::merged(wanted.remove(*name).unwrap_or_default()) != have
        })
        .count()
}

/// How many code tags lie outside every block of `buffer`, a note in `syntax`, in part at least:
/// where a block was before an edit moved it. Nothing is highlighted to tell, for
/// `ACCENT_BENCH_STYLE=blocks:`.
#[cfg(feature = "bench")]
pub fn stray(buffer: &sourceview5::Buffer, syntax: Syntax) -> usize {
    let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), true);
    let offsets = Offsets::new(&text);
    let code = (syntax.code_blocks(&text).iter())
        .flat_map(|block| block.code.iter())
        .map(|r| offsets.char_of(r.start)..offsets.char_of(r.end))
        .collect();
    let code = crate::highlight::merged(code);
    let table = buffer.tag_table();
    looks()
        .iter()
        .filter_map(|name| table.lookup(name))
        .filter(|tag| {
            let have = crate::highlight::runs(buffer, tag);
            !crate::highlight::minus(&have, &code).is_empty()
        })
        .count()
}

/// The note tags' names that code is coloured with.
#[cfg(feature = "bench")]
fn looks() -> Vec<String> {
    STATE.with_borrow(|state| state.looks.iter().map(|(name, _)| name.clone()).collect())
}

/// The runs of `code` in `language`: the ones kept, or else highlighted now if `now`.
pub fn runs(language: &sourceview5::Language, code: &str, now: bool) -> Option<Runs> {
    // Not now: past its time already, so only what is kept.
    match highlight(language, code, (!now).then(Instant::now)) {
        Highlit::All(runs) => Some(runs),
        Highlit::Part(..) => None,
    }
}

/// [`State::highlight`].
fn highlight(language: &sourceview5::Language, code: &str, until: Option<Instant>) -> Highlit {
    STATE.with_borrow_mut(|state| state.highlight(language, code, until))
}

/// Highlight `blocks` in idle time, [`BUDGET`] a turn, then call `then`.
pub fn later(mut blocks: Vec<(sourceview5::Language, String)>, then: impl FnOnce() + 'static) {
    let mut then = Some(then);
    glib::idle_add_local(move || {
        let until = Instant::now() + BUDGET;
        while Instant::now() < until
            && let Some((language, code)) = blocks.last()
        {
            if let Highlit::All(_) = highlight(language, code, Some(until)) {
                blocks.pop();
            }
        }
        if !blocks.is_empty() {
            return glib::ControlFlow::Continue;
        }
        if let Some(then) = then.take() {
            then();
        }
        glib::ControlFlow::Break
    });
}

/// `table`'s tag for the look run name `name` stands for, made with that look the first time.
pub fn tag(table: &gtk::TextTagTable, name: &str) -> Option<gtk::TextTag> {
    if let Some(tag) = table.lookup(name) {
        return Some(tag);
    }
    STATE.with_borrow(|state| {
        let (_, look) = state.looks.iter().find(|(n, _)| n == name)?;
        Some(made(table, name, look))
    })
}

/// A tag named `name` in `table` with the look of `look`.
fn made(table: &gtk::TextTagTable, name: &str, look: &gtk::TextTag) -> gtk::TextTag {
    let tag = gtk::TextTag::new(Some(name));
    mirror(look, &tag);
    table.add(&tag);
    tag
}

/// Give `buffer`'s code tags the looks of the theme now in force.
pub fn restyle(buffer: &impl IsA<gtk::TextBuffer>) {
    let table = buffer.tag_table();
    STATE.with_borrow(|state| {
        state.buffers().for_each(crate::editor::sync_scheme);
        for (name, look) in &state.looks {
            if let Some(tag) = table.lookup(name) {
                mirror(look, &tag);
            }
        }
    });
}

/// Give `buffer`'s code tags the looks of paper's scheme whatever the theme, as a sheet takes
/// them (`preview::Preview::sheet`): the hidden buffers take [`theme::paper_scheme`] while the
/// looks are copied, and the theme's again after, in one go, so no editor's colours change.
///
/// [`theme::paper_scheme`]: crate::theme::paper_scheme
pub fn restyle_for_paper(buffer: &impl IsA<gtk::TextBuffer>) {
    let table = buffer.tag_table();
    let paper = sourceview5::StyleSchemeManager::default().scheme(crate::theme::paper_scheme());
    STATE.with_borrow(|state| {
        for hidden in state.buffers() {
            hidden.set_style_scheme(paper.as_ref());
        }
        for (name, look) in &state.looks {
            if let Some(tag) = table.lookup(name) {
                mirror(look, &tag);
            }
        }
        state.buffers().for_each(crate::editor::sync_scheme);
    });
}

/// [`lookup`], asked once a name: guessing from an extension reads content types.
pub fn language(name: &str) -> Option<sourceview5::Language> {
    let name = name.to_ascii_lowercase();
    STATE.with_borrow_mut(|state| {
        (state.languages.entry(name))
            .or_insert_with_key(|name| lookup(name))
            .clone()
    })
}

impl State {
    /// The runs of `code` in `language`: the ones kept, or else highlighted on from where it was
    /// left, [`SLICE`] lines at a time while `until` is ahead (to the end with none) and one slice
    /// at least when it starts, and kept once they are all read.
    fn highlight(
        &mut self,
        language: &sourceview5::Language,
        code: &str,
        until: Option<Instant>,
    ) -> Highlit {
        let key = key(language, code);
        if let Some(runs) = self.runs.get(&key) {
            return Highlit::All(runs.clone());
        }
        let late = || until.is_some_and(|until| Instant::now() >= until);
        let (mut part, started) = match self.parts.iter().position(|part| part.key == key) {
            Some(at) => (self.parts.remove(at), false),
            None if late() => return Highlit::Part(Runs::default(), 0),
            None => (self.start(language, key), true),
        };
        // One taken up again past `until` is only asked how far it is, and one started now gets a
        // slice at least, its language's definition maybe read meanwhile, so the pass that starts
        // it has something to show.
        let mut go = started || !late();
        while go {
            let rest = &code[part.bytes..];
            let slice =
                (rest.match_indices('\n').nth(SLICE - 1)).map_or(rest.len(), |(at, _)| at + 1);
            let mut end = part.buffer.end_iter();
            let from = end.offset();
            part.buffer.insert(&mut end, &rest[..slice]);
            part.bytes += slice;
            let (start, end) = (part.buffer.iter_at_offset(from), part.buffer.end_iter());
            part.buffer.ensure_highlight(&start, &end);
            self.read(&mut part, start, &end);
            if part.bytes == code.len() {
                self.hidden
                    .entry(part.key.0.clone())
                    .or_default()
                    .push(part.buffer);
                if self.runs.len() >= KEPT {
                    self.runs.clear();
                }
                self.runs.insert(part.key, part.runs.clone());
                return Highlit::All(part.runs);
            }
            go = !late();
        }
        let highlit = Highlit::Part(part.runs.clone(), part.buffer.char_count());
        part.touched = Instant::now();
        self.parts.push(part);
        highlit
    }

    /// A block of `language`, kept by `key`, to be highlighted from its start in a hidden buffer
    /// of its language, emptied. A block left in part [`FORGOTTEN`] ago frees its buffer first.
    fn start(&mut self, language: &sourceview5::Language, key: (String, u64)) -> Part {
        for part in std::mem::take(&mut self.parts) {
            match part.touched.elapsed() < FORGOTTEN {
                true => self.parts.push(part),
                false => self.hidden.entry(part.key.0).or_default().push(part.buffer),
            }
        }
        let buffer = (self.hidden.get_mut(&key.0))
            .and_then(Vec::pop)
            .unwrap_or_else(|| {
                let buffer = sourceview5::Buffer::with_language(language);
                buffer.set_highlight_matching_brackets(false);
                buffer
            });
        // The theme in force, which may have changed with no note open to restyle.
        crate::editor::sync_scheme(&buffer);
        buffer.set_text("");
        Part {
            key,
            buffer,
            runs: Runs::default(),
            bytes: 0,
            touched: Instant::now(),
        }
    }

    /// Read the runs `part`'s buffer has from `at` to `end` onto its runs, a run carrying on from
    /// the last one read joined to it.
    fn read(&mut self, part: &mut Part, mut at: gtk::TextIter, end: &gtk::TextIter) {
        let runs = Rc::make_mut(&mut part.runs);
        while at < *end {
            let mut next = at;
            next.forward_to_tag_toggle(None::<&gtk::TextTag>);
            if next > *end {
                next = *end;
            }
            // The style tags have no names, the context classes' do; the one in front is seen.
            if let Some(look) = at.tags().into_iter().rev().find(|t| t.name().is_none()) {
                let name = self.name(look, &part.key.0);
                let range = at.offset()..next.offset();
                match runs.last_mut() {
                    Some((last, same)) if last.end == range.start && *same == name => {
                        last.end = range.end
                    }
                    _ => runs.push((range, name)),
                }
            }
            at = next;
        }
    }

    /// The note tag's name for `look`, a hidden buffer's tag for `language`, given it the first
    /// time it is seen.
    fn name(&mut self, look: gtk::TextTag, language: &str) -> String {
        if let Some((name, _)) = self.looks.iter().find(|(_, l)| *l == look) {
            return name.clone();
        }
        let name = format!("code:{language}:{}", self.looks.len());
        self.looks.push((name.clone(), look));
        name
    }

    /// Every hidden buffer: the free ones and the ones blocks are highlighted in part in.
    fn buffers(&self) -> impl Iterator<Item = &sourceview5::Buffer> {
        (self.hidden.values().flatten()).chain(self.parts.iter().map(|part| &part.buffer))
    }
}

/// What a block's runs are kept by: its language and a hash of its code.
fn key(language: &sourceview5::Language, code: &str) -> (String, u64) {
    let mut hash = DefaultHasher::new();
    code.hash(&mut hash);
    (language.id().to_string(), hash.finish())
}

/// The GtkSourceView language a block names, as a code tab would colour a file of it: by its id
/// (`rust`, `c`), by a name blocks give it that is no id (`python`, `bash`), or as a file's
/// extension (`py`, `rs`, `ts`). `name` is in lower case.
fn lookup(name: &str) -> Option<sourceview5::Language> {
    let id = match name {
        "python" => "python3",
        "bash" | "shell" | "zsh" => "sh",
        "javascript" => "js",
        "c++" => "cpp",
        "tex" => "latex",
        "golang" => "go",
        "dockerfile" => "docker",
        // A saved search's query (`data/language-specs/accent-search.lang`).
        "search" => "accent-search",
        _ => name,
    };
    let manager = sourceview5::LanguageManager::default();
    manager
        .language(id)
        .or_else(|| manager.guess_language(Some(format!("block.{name}")), None))
}

/// Give `to` the look of `from`: its colours, weight, slant, underline and strike.
fn mirror(from: &gtk::TextTag, to: &gtk::TextTag) {
    let foreground = from.foreground_rgba().filter(|_| from.is_foreground_set());
    let background = from.background_rgba().filter(|_| from.is_background_set());
    to.set_foreground_rgba(foreground.as_ref());
    to.set_background_rgba(background.as_ref());
    to.set_weight(from.weight());
    to.set_property("weight-set", from.is_weight_set());
    to.set_style(from.style());
    to.set_property("style-set", from.is_style_set());
    to.set_underline(from.underline());
    to.set_property("underline-set", from.is_underline_set());
    to.set_strikethrough(from.is_strikethrough());
    to.set_property("strikethrough-set", from.is_strikethrough_set());
}

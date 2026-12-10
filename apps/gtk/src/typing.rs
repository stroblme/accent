//! A note's typing helpers for lists, fences, pairs and tables, and a code tab's brackets. An org
//! note continues its lists and lines up its tables by org's rules, and has no fences.
//!
//! Pure functions inspect the current line so decisions can be tested without a display;
//! `install` supplies widget integration. Re-parsing the whole note per key is unnecessary:
//! list markers are local, a fence typed is matched against the fences around it, and
//! `markdown::table_key` or `org::table_key` inspects nearby pipe-delimited lines.
//!
//! Each edit is one user action for Undo. `editor::keys` decides which presses reach
//! [`on_key`], giving completion and multiple carets priority.

use crate::editor::{self, caret, line_end, line_prefix};
use accent_core::markdown::{self, TableKey};
use accent_core::note::Syntax;
use accent_core::org;
use gtk::prelude::*;
use gtk::{gdk, glib};
use sourceview5::prelude::ViewExt as _;
use std::cell::Cell;

/// Auto-paired delimiters. Omit Markdown emphasis because inserted partners often obstruct typing.
const PAIRS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];

/// Selection-only wrapping delimiters.
/// Backticks must not auto-pair because stepping over partners prevents typing triple-backtick fences.
const WRAPPERS: [char; 4] = ['*', '_', '~', '`'];

thread_local! {
    /// Whether Tab nests a list item with a tab instead of spaces, as Preferences says.
    static LIST_TABS: Cell<bool> = const { Cell::new(false) };
}

/// Nest list items with a tab (`true`) or with spaces up to the parent's text (`false`).
pub fn set_list_tabs(tabs: bool) {
    LIST_TABS.set(tabs);
}

/// What Return does to the line it was pressed on.
#[derive(Debug, PartialEq, Eq)]
pub enum Continue {
    /// The new line starts with this, so the list, enumeration or quote carries on.
    Insert(String),
    /// The line holds a marker and nothing else: the marker goes and the list ends, the way
    /// every editor with list continuation ends one.
    Unlist,
}

/// What a typed delimiter does.
#[derive(Debug, PartialEq, Eq)]
pub enum Pair {
    /// Insert both, caret between them.
    Insert(char, char),
    /// Put the two around the selection.
    Wrap(char, char),
    /// The closer typed is already sitting under the caret: move over it instead of doubling it.
    StepOver,
    /// Nothing to do; the key is the user's.
    Plain,
}

/// Continue `line` before the caret on Return, preserving indentation.
///
/// Recognise bullet, numbered, task and quote markers. Tasks continue unchecked; numbers increment.
/// Org has no quote marker, and a `*` at the start of its line opens a heading.
pub fn continuation(line: &str, syntax: Syntax) -> Option<Continue> {
    let indent = &line[..line.len() - line.trim_start_matches([' ', '\t']).len()];
    let rest = &line[indent.len()..];
    let org = syntax == Syntax::Org;

    if !org && let Some(body) = rest.strip_prefix('>') {
        let body = body.strip_prefix(' ').unwrap_or(body);
        return Some(match body.is_empty() {
            true => Continue::Unlist,
            false => Continue::Insert(format!("{indent}> ")),
        });
    }

    if let Some(bullet) = rest
        .chars()
        .next()
        .filter(|c| "-*+".contains(*c) && !(org && *c == '*' && indent.is_empty()))
        && let Some(body) = rest[bullet.len_utf8()..].strip_prefix(' ')
    {
        // A task item keeps its brackets but never its tick.
        if let Some(after) = task_body(body, syntax) {
            return Some(match after.is_empty() {
                true => Continue::Unlist,
                false => Continue::Insert(format!("{indent}{bullet} [ ] ")),
            });
        }
        return Some(match body.is_empty() {
            true => Continue::Unlist,
            false => Continue::Insert(format!("{indent}{bullet} ")),
        });
    }

    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let after = &rest[digits.len()..];
    if let Some(delimiter) = after.chars().next().filter(|c| *c == '.' || *c == ')')
        && let Some(body) = after[1..].strip_prefix(' ')
        // A number too long to count on is not an enumeration anyone is writing.
        && let Ok(n) = digits.parse::<u32>()
    {
        return Some(match body.is_empty() {
            true => Continue::Unlist,
            false => Continue::Insert(format!("{indent}{}{delimiter} ", n + 1)),
        });
    }
    None
}

/// Continue YAML frontmatter sequence items with their indentation; empty items end the sequence.
pub fn sequence_item(line: &str) -> Option<Continue> {
    let indent = &line[..line.len() - line.trim_start_matches([' ', '\t']).len()];
    let body = line[indent.len()..].strip_prefix("- ")?;
    Some(match body.is_empty() {
        true => Continue::Unlist,
        false => Continue::Insert(format!("{indent}- ")),
    })
}

/// Return the starting column for wrapped rows of `line`.
///
/// With `markers`, note lists, tasks and quotes wrap behind their existing marker. Other
/// indented lines wrap one `level` deeper to distinguish continuations; unindented lines
/// start at 0. [`continuation`] shares marker parsing, but this measures the current marker,
/// not the next number. Tabs advance to multiples of `tab_width`; marker syntax is ASCII.
pub fn wrap_column(line: &str, tab_width: usize, level: usize, markers: bool) -> usize {
    match wrap_head(line, tab_width, markers) {
        (0, "") => 0,
        (columns, "") => columns + level,
        (columns, marker) => columns + marker.len(),
    }
}

/// Return indent column and following marker text for wrapped rows.
/// [`wrap_column`] counts columns; wrap::measure uses styled marker widths for proportional fonts.
pub fn wrap_head(line: &str, tab_width: usize, markers: bool) -> (usize, &str) {
    let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
    let columns = line[..indent].bytes().fold(0, |column, byte| match byte {
        b'\t' => (column / tab_width + 1) * tab_width,
        _ => column + 1,
    });
    let marker = match markers {
        true => marker_width(&line[indent..]),
        false => 0,
    };
    (columns, &line[indent..indent + marker])
}

/// Whether `line` contains only indent and a list, task or quote marker, or bare indent.
///
/// Ghost text is suppressed here because there is no content to complete. [`continuation`]
/// shares the same empty-marker rule used to end lists.
pub fn marker_only(line: &str) -> bool {
    match continuation(line, Syntax::Markdown) {
        Some(Continue::Unlist) => true,
        Some(Continue::Insert(_)) => false,
        None => !line.is_empty() && line.trim_start_matches([' ', '\t']).is_empty(),
    }
}

/// Return Tab's indent for an item on `line`, or `None` to leave prose and blank lines to the view.
///
/// Use the marker's width in spaces, so nested text aligns with the parent's text and wrapped
/// rows ([`wrap_column`]), or one tab with `tabs` or on a tab-indented line, where spaces before
/// a tab would vanish into its stop. Caret position does not matter.
pub fn list_indent(line: &str, tabs: bool) -> Option<String> {
    let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
    let width = marker_width(&line[indent..]);
    match (width > 0, tabs || line[..indent].contains('\t')) {
        (false, _) => None,
        (true, true) => Some("\t".to_string()),
        (true, false) => Some(" ".repeat(width)),
    }
}

/// What Tab over a selection makes of `line`'s indent: [`list_indent`] more for an item, a tab
/// more for any other line but an empty one or an org heading.
fn indented(line: &str, syntax: Syntax, tabs: bool) -> Option<String> {
    let lead = &line[..line.len() - line.trim_start_matches([' ', '\t']).len()];
    if line.is_empty() || (syntax == Syntax::Org && line.starts_with('*')) {
        return None;
    }
    let unit = list_indent(line, tabs).unwrap_or_else(|| "\t".to_string());
    Some(unit + lead)
}

/// Tab's indent for a blank `line` under `above`, the nearest line with text in it: what Return
/// and then Tab would have given a nested item there ([`indented`]), so typing `- ` after it
/// nests the same way. `None` once `line` is that deep, or when `above` is no item.
fn blank_indent(line: &str, above: &str, syntax: Syntax, tabs: bool) -> Option<String> {
    if !line.trim_start_matches([' ', '\t']).is_empty() {
        return None;
    }
    list_indent(above, tabs)?;
    indented(above, syntax, tabs).filter(|indent| line.len() < indent.len())
}

/// What Shift+Tab makes of `line`'s indent. An item loses what Tab gave it, a leading tab or
/// its marker's width in spaces, so the two keys undo each other at any depth; the view's own
/// took `level` columns off, which skipped a level of `- ` items. Any other line goes back to
/// the stop before its indent, as code does ([`editor::stop_before`]).
fn outdented(line: &str, tab_width: usize, level: usize) -> String {
    let lead = &line[..line.len() - line.trim_start_matches([' ', '\t']).len()];
    let width = marker_width(&line[lead.len()..]);
    if width == 0 {
        return editor::stop_before(lead, tab_width, level);
    }
    if let Some(rest) = lead.strip_prefix('\t') {
        return rest.to_string();
    }
    let spaces = lead.len() - lead.trim_start_matches(' ').len();
    lead[spaces.min(width)..].to_string()
}

/// Return the opening list/quote marker width including spaces, or 0.
/// Task brackets are content, so wrapping aligns beneath the opening bracket.
fn marker_width(rest: &str) -> usize {
    let head = if rest.starts_with(['>', '-', '*', '+']) {
        1
    } else {
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        if digits == 0 || !rest[digits..].starts_with(['.', ')']) {
            return 0;
        }
        digits + 1
    };
    let spaces = rest[head..].len() - rest[head..].trim_start_matches(' ').len();
    // A marker is only a marker with a space behind it — `-no space` is a word. `>` is the
    // exception `continuation` also makes: `>quoted` is a quote all the same.
    match spaces > 0 || rest.starts_with('>') {
        true => head + spaces,
        false => 0,
    }
}

/// The text of a task item after its `[ ]`, or `None` when `body` does not start with one: a
/// note's box is open, `[/]` under way or done, org's `[-]` under way.
fn task_body(body: &str, syntax: Syntax) -> Option<&str> {
    let rest = body.strip_prefix('[')?;
    let under_way = match syntax {
        Syntax::Markdown => '/',
        Syntax::Org => '-',
    };
    let tick = rest
        .chars()
        .next()
        .filter(|c| matches!(c, ' ' | 'x' | 'X') || *c == under_way)?;
    let rest = rest[tick.len_utf8()..].strip_prefix(']')?;
    Some(rest.strip_prefix(' ').unwrap_or(rest))
}

/// Choose the effect of typing `ch`; `next` is the character after the caret, and `selection` allows wrapping.
///
/// Open pairs only before whitespace, closing delimiters or line ends, avoiding unwanted
/// closing characters when correcting text inside a word.
pub fn pair(ch: char, next: Option<char>, selection: bool) -> Pair {
    if selection {
        return match surround(ch) {
            Some((open, close)) => Pair::Wrap(open, close),
            None => Pair::Plain,
        };
    }
    if PAIRS.iter().any(|(_, close)| *close == ch) && next == Some(ch) {
        return Pair::StepOver;
    }
    match PAIRS.iter().find(|(open, _)| *open == ch) {
        Some((open, close))
            if next.is_none_or(|n| n.is_whitespace() || PAIRS.iter().any(|(_, c)| *c == n)) =>
        {
            Pair::Insert(*open, *close)
        }
        _ => Pair::Plain,
    }
}

/// The two delimiters `ch` puts around a selection, or `None` if it puts none.
fn surround(ch: char) -> Option<(char, char)> {
    PAIRS
        .iter()
        .find(|(open, close)| *open == ch || *close == ch)
        .copied()
        .or_else(|| WRAPPERS.contains(&ch).then_some((ch, ch)))
}

/// Delete an empty delimiter pair with one Backspace rather than leaving its closing partner.
pub fn deletes_pair(prev: char, next: Option<char>) -> bool {
    PAIRS
        .iter()
        .any(|(open, close)| *open == prev && next == Some(*close))
}

/// The fence Return should write under `line` to close the block it opens, or `None`.
///
/// `line` opens a block only where `above` leaves none open: otherwise it closes that block or
/// is code in it. The closer is needed when the note would then end inside a block, as when no
/// fence below matches it, or when the ones below pair up among themselves. It repeats the
/// opener's run, so ```` ```` ```` is closed by four backticks and `~~~` by tildes.
pub fn closing_fence(above: &str, line: &str, rest: &str) -> Option<String> {
    let (ch, run, info) = fence(line)?;
    // `\w*`: an info string is a language name, and anything else on the line means the fence is
    // being edited rather than opened.
    let named = info
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '+'));
    if !named || open_after(None, above).is_some() {
        return None;
    }
    open_after(Some((ch, run)), rest)
        .is_some()
        .then(|| ch.to_string().repeat(run))
}

/// A fence line's character, the length of its run and its info string, by CommonMark: three
/// backticks or tildes or more, and no backtick in a backtick fence's info string.
fn fence(line: &str) -> Option<(char, usize, &str)> {
    let line = line.trim_start();
    let ch = line.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let run = line.len() - line.trim_start_matches(ch).len();
    let info = line[run..].trim();
    (run >= 3 && !(ch == '`' && info.contains('`'))).then_some((ch, run, info))
}

/// The fence `text` leaves open, given the one open before it: a block closes on a fence of its
/// own character, at least as long and with no info string, and anything else in it is code.
fn open_after(mut open: Option<(char, usize)>, text: &str) -> Option<(char, usize)> {
    for line in text.lines() {
        match (open, fence(line)) {
            (Some((ch, run)), Some((c, n, ""))) if c == ch && n >= run => open = None,
            (None, Some((c, n, _))) => open = Some((c, n)),
            _ => {}
        }
    }
    open
}

// ------------------------------------------------------------------------------- the keys

/// What a note does with a press `editor::keys` has offered to nobody else. Every accelerator
/// keeps its key: a modifier here is a chord, not typing.
pub fn on_key(
    view: &sourceview5::View,
    syntax: Syntax,
    key: gdk::Key,
    state: gdk::ModifierType,
) -> glib::Propagation {
    // A read-only view, a presented notebook's cell say, is not typed into.
    if !view.is_editable()
        || state.intersects(
            gdk::ModifierType::CONTROL_MASK
                | gdk::ModifierType::ALT_MASK
                | gdk::ModifierType::META_MASK,
        )
    {
        return glib::Propagation::Proceed;
    }
    match key {
        gdk::Key::Return | gdk::Key::KP_Enter => on_return(view, syntax),
        gdk::Key::BackSpace => on_backspace(view),
        gdk::Key::Tab | gdk::Key::KP_Tab => on_tab(view, syntax),
        gdk::Key::ISO_Left_Tab => {
            if !in_table(view, syntax, TableKey::BackTab) {
                let (tab, level) = (view.tab_width() as usize, editor::indent_width(view));
                editor::reindent(view, |line| Some(outdented(line, tab, level)));
                view.scroll_mark_onscreen(&view.buffer().get_insert());
            }
            glib::Propagation::Stop
        }
        _ => match key.to_unicode().filter(|c| !c.is_control()) {
            Some(ch) => on_char(view, ch),
            None => glib::Propagation::Proceed,
        },
    }
}

/// Indent a list, task, enumeration or quote with Tab from anywhere on its line.
///
/// The marker's width aligns nested content with the parent's text and wraps. Insert at
/// line start to preserve the caret's text position; other lines leave Tab to the view, an org
/// heading's too. Over a selection of whole lines each line takes its own: an item its marker's
/// width, any other line a tab, as the view gives it.
fn on_tab(view: &sourceview5::View, syntax: Syntax) -> glib::Propagation {
    if in_table(view, syntax, TableKey::Tab) {
        return glib::Propagation::Stop;
    }
    let buffer = view.buffer();
    if let Some((start, end)) = buffer.selection_bounds() {
        // Within a line, a selection is replaced by the tab, as anywhere else.
        if start.line() == end.line() && !(start.starts_line() && end.ends_line()) {
            return glib::Propagation::Proceed;
        }
        editor::reindent(view, |line| indented(line, syntax, LIST_TABS.get()));
        view.scroll_mark_onscreen(&buffer.get_insert());
        return glib::Propagation::Stop;
    }
    let at = caret(&buffer);
    let mut start = at;
    start.set_line_offset(0);
    let line = buffer.text(&start, &line_end(&buffer, at.line()), true);
    let heading = syntax == Syntax::Org && line.starts_with('*');
    let Some(indent) = list_indent(&line, LIST_TABS.get()).filter(|_| !heading) else {
        return on_blank_tab(view, syntax, &line, start);
    };
    buffer.begin_user_action();
    buffer.insert(&mut start, &indent);
    buffer.end_user_action();
    glib::Propagation::Stop
}

/// Tab on a blank line under a list item gives it the nested item's indent ([`blank_indent`]),
/// so a `- ` typed after it lands where Return and then Tab would have put it.
fn on_blank_tab(
    view: &sourceview5::View,
    syntax: Syntax,
    line: &str,
    mut start: gtk::TextIter,
) -> glib::Propagation {
    let buffer = view.buffer();
    if verbatim(&buffer, &start) {
        return glib::Propagation::Proceed;
    }
    let above = (0..start.line()).rev().find_map(|n| {
        let from = buffer.iter_at_line(n)?;
        let text = buffer.text(&from, &line_end(&buffer, n), true);
        (!text.trim().is_empty()).then(|| text.to_string())
    });
    let indent = above.and_then(|above| blank_indent(line, &above, syntax, LIST_TABS.get()));
    let Some(indent) = indent else {
        return glib::Propagation::Proceed;
    };
    let mut end = line_end(&buffer, start.line());
    buffer.begin_user_action();
    buffer.delete(&mut start, &mut end);
    buffer.insert(&mut start, &indent);
    buffer.end_user_action();
    buffer.place_cursor(&start);
    glib::Propagation::Stop
}

fn on_return(view: &sourceview5::View, syntax: Syntax) -> glib::Propagation {
    let buffer = view.buffer();
    if buffer.has_selection() {
        return glib::Propagation::Proceed;
    }
    let caret = caret(&buffer);
    let mut start = caret;
    start.set_line_offset(0);
    let line = line_prefix(&buffer, &caret).to_string();

    // The fence rule runs before the code-block guard on purpose: by the time Return arrives the
    // opening line is usually already tagged as the block it opened.
    let markdown = syntax == Syntax::Markdown;
    // The text around is read only for a line that looks like a fence.
    if markdown && caret.ends_line() && fence(&line).is_some() {
        let above = buffer.text(&buffer.start_iter(), &start, true);
        let rest = buffer.text(&caret, &buffer.end_iter(), true);
        if let Some(fence) = closing_fence(&above, &line, &rest) {
            let indent: String = line
                .chars()
                .take_while(|c| *c == ' ' || *c == '\t')
                .collect();
            let at_line = caret.line();
            let mut at = caret;
            buffer.begin_user_action();
            buffer.insert(&mut at, &format!("\n\n{indent}{fence}"));
            buffer.end_user_action();
            // The blank line between the two fences, which is where the code goes.
            let inside = buffer
                .iter_at_line(at_line + 1)
                .unwrap_or_else(|| buffer.end_iter());
            buffer.place_cursor(&inside);
            view.scroll_mark_onscreen(&buffer.get_insert());
            return glib::Propagation::Stop;
        }
    }
    // An org drawer is tagged as front matter is, and holds no YAML.
    let yaml = markdown && tagged(&buffer, &start, "frontmatter");
    if verbatim(&buffer, &start) && !yaml {
        return glib::Propagation::Proceed;
    }
    if in_table(view, syntax, TableKey::Enter) {
        return glib::Propagation::Stop;
    }

    let next = match yaml {
        true => sequence_item(&line),
        false => continuation(&line, syntax),
    };
    match next {
        Some(Continue::Insert(prefix)) => {
            let mut at = caret;
            buffer.begin_user_action();
            buffer.insert(&mut at, &format!("\n{prefix}"));
            buffer.end_user_action();
        }
        // Only at the end of the line: in the middle of one, Return is a split and the marker
        // still belongs to the text that stays behind.
        Some(Continue::Unlist) if caret.ends_line() => {
            let (mut s, mut e) = (start, caret);
            buffer.begin_user_action();
            buffer.delete(&mut s, &mut e);
            buffer.end_user_action();
        }
        _ => return glib::Propagation::Proceed,
    }
    view.scroll_mark_onscreen(&buffer.get_insert());
    glib::Propagation::Stop
}

fn on_backspace(view: &sourceview5::View) -> glib::Propagation {
    let buffer = view.buffer();
    if buffer.has_selection() {
        return glib::Propagation::Proceed;
    }
    let caret = caret(&buffer);
    let mut before = caret;
    if !before.backward_char() || !deletes_pair(before.char(), char_at(&caret)) {
        return glib::Propagation::Proceed;
    }
    let mut after = caret;
    after.forward_char();
    buffer.begin_user_action();
    buffer.delete(&mut before, &mut after);
    buffer.end_user_action();
    glib::Propagation::Stop
}

fn on_char(view: &sourceview5::View, ch: char) -> glib::Propagation {
    if surround(ch).is_none() {
        return glib::Propagation::Proceed;
    }
    let buffer = view.buffer();
    let selection = buffer.selection_bounds();
    let at = caret(&buffer);
    // Code and frontmatter are verbatim: a bracket there is data, not markup.
    if selection.is_none() && verbatim(&buffer, &at) {
        return glib::Propagation::Proceed;
    }
    apply(view, pair(ch, char_at(&at), selection.is_some()))
}

/// A bracket or Backspace in a code tab with a language: paired, stepped over, put around the
/// selection and taken back as a pair as in a note, but not in a comment or a string. Brackets
/// only: a quote cannot tell an opening one from a closing one, nor an apostrophe from either.
pub fn on_code_key(
    view: &sourceview5::View,
    key: gdk::Key,
    state: gdk::ModifierType,
) -> glib::Propagation {
    use sourceview5::prelude::BufferExt as _;
    let language = view
        .buffer()
        .downcast_ref::<sourceview5::Buffer>()
        .and_then(|source| source.language());
    if state.intersects(
        gdk::ModifierType::CONTROL_MASK
            | gdk::ModifierType::ALT_MASK
            | gdk::ModifierType::META_MASK,
    ) || !view.is_editable()
        || language.is_none()
    {
        return glib::Propagation::Proceed;
    }
    if key == gdk::Key::BackSpace {
        return on_backspace(view);
    }
    let Some(ch) = key
        .to_unicode()
        .filter(|ch| PAIRS.iter().any(|(open, close)| open == ch || close == ch))
    else {
        return glib::Propagation::Proceed;
    };
    let buffer = view.buffer();
    let at = caret(&buffer);
    let pair = pair(ch, char_at(&at), buffer.has_selection());
    // The closer stepped over is the code's own, and nothing pairs with the caret in a comment or
    // a string.
    let skip = match pair {
        Pair::StepOver => quoted(&buffer, &at),
        Pair::Insert(..) => inside(&buffer, &at),
        _ => false,
    };
    if skip {
        return glib::Propagation::Proceed;
    }
    apply(view, pair)
}

/// Carry out what a typed delimiter does, as one user action.
fn apply(view: &sourceview5::View, pair: Pair) -> glib::Propagation {
    let buffer = view.buffer();
    let selection = buffer.selection_bounds();
    let at = caret(&buffer);
    match pair {
        Pair::Wrap(open, close) => {
            let Some((s, e)) = selection else {
                return glib::Propagation::Proceed;
            };
            // Marks rather than iters: the first insert invalidates both. Gravities are chosen so
            // the selection ends up around the original text, delimiters outside it, which is
            // what makes wrapping twice work.
            let from = buffer.create_mark(None, &s, false);
            let to = buffer.create_mark(None, &e, true);
            buffer.begin_user_action();
            let mut at = buffer.iter_at_mark(&to);
            buffer.insert(&mut at, &close.to_string());
            let mut at = buffer.iter_at_mark(&from);
            buffer.insert(&mut at, &open.to_string());
            buffer.end_user_action();
            // Cursor at the end of the wrapped text, the way a selection normally ends up.
            buffer.select_range(&buffer.iter_at_mark(&to), &buffer.iter_at_mark(&from));
            buffer.delete_mark(&from);
            buffer.delete_mark(&to);
        }
        Pair::Insert(open, close) => {
            let mut at = at;
            buffer.begin_user_action();
            buffer.insert(&mut at, &format!("{open}{close}"));
            buffer.end_user_action();
            let mut back = caret(&buffer);
            back.backward_char();
            buffer.place_cursor(&back);
        }
        Pair::StepOver => {
            let mut at = at;
            at.forward_char();
            buffer.place_cursor(&at);
        }
        Pair::Plain => return glib::Propagation::Proceed,
    }
    view.scroll_mark_onscreen(&buffer.get_insert());
    glib::Propagation::Stop
}

/// Handle Tab, Shift+Tab or Return in an unselected table through markdown::table_key or
/// org::table_key. Realignment and row changes form one undo step; return whether handled.
/// Multi-caret dispatch takes these keys first.
fn in_table(view: &sourceview5::View, syntax: Syntax, key: TableKey) -> bool {
    let buffer = view.buffer();
    let at = caret(&buffer);
    let mut start = at;
    start.set_line_offset(0);
    if buffer.has_selection() || verbatim(&buffer, &start) {
        return false;
    }
    let line_text = |line: i32| match buffer.iter_at_line(line) {
        Some(start) => buffer
            .text(&start, &line_end(&buffer, line), true)
            .to_string(),
        None => String::new(),
    };
    // The run of lines holding a pipe around the caret's: as far as any table here can reach.
    let piped = |line: i32| line_text(line).contains('|');
    let (mut first, mut last) = (at.line(), at.line());
    while first > 0 && piped(first - 1) {
        first -= 1;
    }
    while last + 1 < buffer.line_count() && piped(last + 1) {
        last += 1;
    }
    let lines: Vec<String> = (first..=last).map(line_text).collect();
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let row = (at.line() - first) as usize;
    let table_key = match syntax {
        Syntax::Markdown => markdown::table_key,
        Syntax::Org => org::table_key,
    };
    let Some(edit) = table_key(&lines, row, at.line_offset() as usize, key) else {
        return false;
    };
    let top = first + edit.lines.start as i32;
    let text = edit.text.join("\n");
    let mut from = buffer.iter_at_line(top).unwrap_or(start);
    let mut to = line_end(&buffer, first + edit.lines.end as i32 - 1);
    if buffer.text(&from, &to, true) != text {
        buffer.begin_user_action();
        buffer.delete(&mut from, &mut to);
        buffer.insert(&mut from, &text);
        buffer.end_user_action();
    }
    let (line, column) = edit.caret;
    let mut landing = line_end(&buffer, top + line as i32);
    landing.set_line_offset(column as i32);
    buffer.place_cursor(&landing);
    view.scroll_mark_onscreen(&buffer.get_insert());
    true
}

/// The character the iter sits in front of, or `None` at the end of the buffer.
fn char_at(iter: &gtk::TextIter) -> Option<char> {
    (!iter.is_end()).then(|| iter.char())
}

/// Whether the character at `iter` is in a comment or a string, by the language's highlighting.
fn quoted(buffer: &gtk::TextBuffer, iter: &gtk::TextIter) -> bool {
    use sourceview5::prelude::BufferExt as _;
    let Some(source) = buffer.downcast_ref::<sourceview5::Buffer>() else {
        return false;
    };
    let mut start = *iter;
    start.set_line_offset(0);
    // Highlighting runs in idle time, and the line was typed a moment ago.
    source.ensure_highlight(&start, &line_end(buffer, iter.line()));
    ["comment", "string"]
        .iter()
        .any(|class| source.iter_has_context_class(iter, class))
}

/// Whether a caret at `at` is inside a comment or a string: the character before it is, and so
/// is the one after it unless the line ends there.
fn inside(buffer: &gtk::TextBuffer, at: &gtk::TextIter) -> bool {
    let mut before = *at;
    !at.starts_line()
        && before.backward_char()
        && quoted(buffer, &before)
        && (at.ends_line() || quoted(buffer, at))
}

/// Whether `iter` is inside a code block or the frontmatter, where none of this applies but
/// front matter's own lists ([`sequence_item`]).
pub(crate) fn verbatim(buffer: &gtk::TextBuffer, iter: &gtk::TextIter) -> bool {
    [crate::highlight::CODEBLOCK, "frontmatter"]
        .iter()
        .any(|name| tagged(buffer, iter, name))
}

/// Whether the styling pass has tagged `iter` with the tag called `name`.
fn tagged(buffer: &gtk::TextBuffer, iter: &gtk::TextIter, name: &str) -> bool {
    buffer
        .tag_table()
        .lookup(name)
        .is_some_and(|tag| iter.has_tag(&tag))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inserts(line: &str) -> String {
        match continuation(line, Syntax::Markdown) {
            Some(Continue::Insert(s)) => s,
            other => panic!("{line:?} gave {other:?}"),
        }
    }

    #[test]
    fn a_list_item_carries_its_marker_to_the_next_line() {
        assert_eq!(inserts("- item"), "- ");
        assert_eq!(inserts("* item"), "* ");
        assert_eq!(inserts("+ item"), "+ ");
        assert_eq!(inserts("    - nested"), "    - ", "the indent comes along");
        assert_eq!(inserts("> quoted"), "> ");
    }

    /// Front matter is YAML: a `- ` item carries on at its indent and an empty one ends the
    /// sequence, while what the body would continue, a quote or a task's brackets, does not.
    #[test]
    fn a_front_matter_sequence_carries_on() {
        assert_eq!(
            sequence_item("  - draft"),
            Some(Continue::Insert("  - ".into()))
        );
        assert_eq!(
            sequence_item("- [x] y"),
            Some(Continue::Insert("- ".into()))
        );
        assert_eq!(sequence_item("  - "), Some(Continue::Unlist));
        assert_eq!(sequence_item("tags: [a, b]"), None);
        assert_eq!(sequence_item("> quoted"), None);
        assert_eq!(sequence_item("1. first"), None);
    }

    #[test]
    fn an_enumeration_counts_on() {
        assert_eq!(inserts("1. first"), "2. ");
        assert_eq!(inserts("9) ninth"), "10) ");
        assert_eq!(inserts("  12. twelfth"), "  13. ");
    }

    /// What a wrapped line hangs behind: a note's list or quote marker, and otherwise one level
    /// deeper than the line's own indent, in a note and in code alike.
    #[test]
    fn a_wrapped_line_hangs_behind_its_own_gutter() {
        // A note's rule, markers on, here with 8-column tabs and levels.
        let note = |line| wrap_column(line, 8, 8, true);
        assert_eq!(note("- item"), 2);
        assert_eq!(note("* item"), 2);
        assert_eq!(note("1. first"), 3);
        assert_eq!(note("9) ninth"), 3, "the marker it has, not the next one");
        assert_eq!(note("12. twelfth"), 4);
        assert_eq!(note("  - nested"), 4, "the indent counts");
        assert_eq!(note("  - [ ] task"), 4, "the box is content, not marker");
        assert_eq!(note("\t- tabbed"), 10, "a tab reaches the next tab stop");
        assert_eq!(note("> quoted"), 2);
        assert_eq!(note(">quoted"), 1, "a quote needs no space");
        assert_eq!(
            note("    continued"),
            12,
            "a plain indent hangs a level deeper"
        );
        for line in [
            "",
            "plain text",
            "# Head",
            "-no space",
            "*emphasis*",
            "1.no",
        ] {
            assert_eq!(note(line), 0, "{line:?}");
        }
        // Code: four-column tabs and levels, and no markers.
        let code = |line| wrap_column(line, 4, 4, false);
        assert_eq!(code("    body();"), 8);
        assert_eq!(code("\t\tbody();"), 12);
        assert_eq!(code("  \tbody();"), 8, "a tab after spaces stops at 4");
        assert_eq!(code(" * a comment"), 5, "a star in code is not a bullet");
        assert_eq!(code("fn main() {"), 0);
    }

    /// The marker a wrap hangs behind is handed over as text, for the view to measure in its own
    /// font, with the column its indent reaches.
    #[test]
    fn a_wrap_hangs_behind_the_marker_text_after_its_indent() {
        let head = |line| wrap_head(line, 8, true);
        assert_eq!(head("- item"), (0, "- "));
        assert_eq!(head("  10.  item"), (2, "10.  "));
        assert_eq!(head("\t> quoted"), (8, "> "));
        assert_eq!(head("  - [ ] task"), (2, "- "));
        assert_eq!(head("    continued"), (4, ""));
        assert_eq!(
            wrap_head("- item", 8, false),
            (0, ""),
            "code has no markers"
        );
    }

    /// What Return on a list item leaves behind, and so the line ghost text stays off.
    #[test]
    fn a_marker_only_line_is_what_return_leaves_behind() {
        for line in ["- ", "  - ", "1. ", "- [ ] ", "> ", "    "] {
            assert!(marker_only(line), "{line:?}");
        }
        for line in ["", "- item", "plain", "-no space"] {
            assert!(!marker_only(line), "{line:?}");
        }
    }

    /// One indent step is the marker's own width, so a nested item starts where its parent's
    /// text does. A line already indented with tabs keeps them.
    #[test]
    fn indenting_an_item_steps_by_its_own_marker() {
        assert_eq!(list_indent("- ", false).as_deref(), Some("  "));
        assert_eq!(list_indent("  - ", false).as_deref(), Some("  "));
        assert_eq!(list_indent("1. ", false).as_deref(), Some("   "));
        assert_eq!(list_indent("12. ", false).as_deref(), Some("    "));
        assert_eq!(
            list_indent("- [ ] ", false).as_deref(),
            Some("  "),
            "the box is content"
        );
        assert_eq!(
            list_indent("\t- ", false).as_deref(),
            Some("\t"),
            "tabs stay tabs"
        );
        assert_eq!(
            list_indent("- ", true).as_deref(),
            Some("\t"),
            "or tabs as set"
        );
    }

    /// Shift+Tab takes back what Tab gave an item, at every depth: a fourth-level `- ` item goes
    /// to the third, where taking the Indent Width's four columns off sent it to the second.
    #[test]
    fn back_tab_undoes_tab_on_an_item() {
        for item in ["- d", "1. d", "12. d", "- [ ] d", "> d", "\t- d"] {
            let mut line = item.to_string();
            let mut depths = vec![line.clone()];
            for _ in 0..3 {
                line = list_indent(&line, false).unwrap() + &line;
                depths.push(line.clone());
            }
            for depth in depths.iter().rev().skip(1) {
                let lead = outdented(&line, 4, 4);
                line = lead + line.trim_start_matches([' ', '\t']);
                assert_eq!(&line, depth, "{item:?}");
            }
        }
        assert_eq!(outdented("      - d", 4, 4), "    ");
        // An item short of its marker's width goes to the margin; a heading has no indent.
        assert_eq!(outdented(" - d", 4, 4), "");
        assert_eq!(outdented("* heading", 4, 4), "");
    }

    /// Tab on a blank line under an item gives what Return and then Tab give, with spaces and
    /// with tabs alike, so a `- ` typed after either nests the same way; Shift+Tab takes it back.
    #[test]
    fn tab_on_a_blank_line_nests_as_return_and_tab_do() {
        for tabs in [false, true] {
            for parent in ["- a", "1. a", "  - b", "\t- c", "- [ ] d"] {
                let Some(Continue::Insert(item)) = continuation(parent, Syntax::Markdown) else {
                    panic!("{parent:?}");
                };
                let nested = list_indent(&item, tabs).unwrap() + &item;
                let lead = &nested[..nested.len() - item.trim_start().len()];
                let blank = blank_indent("", parent, Syntax::Markdown, tabs);
                assert_eq!(blank.as_deref(), Some(lead), "{parent:?} {tabs}");
            }
        }
        assert_eq!(
            blank_indent("", "- a", Syntax::Markdown, false).as_deref(),
            Some("  ")
        );
        assert_eq!(
            blank_indent("", "1. a", Syntax::Markdown, false).as_deref(),
            Some("   ")
        );
        assert_eq!(
            blank_indent("", "- a", Syntax::Markdown, true).as_deref(),
            Some("\t")
        );
        assert_eq!(
            blank_indent("  ", "- a", Syntax::Markdown, false),
            None,
            "deep enough"
        );
        assert_eq!(blank_indent("", "prose", Syntax::Markdown, false), None);
        assert_eq!(blank_indent("x", "- a", Syntax::Markdown, false), None);
        assert_eq!(blank_indent("", "* Heading", Syntax::Org, false), None);
        assert_eq!(outdented("  ", 4, 4), "", "Shift+Tab takes it back");
    }

    /// A line that is no item goes back a stop, as in code, a tab at a time where it has tabs.
    #[test]
    fn back_tab_on_prose_goes_to_the_stop_before() {
        assert_eq!(outdented("\t\tprose", 4, 4), "\t");
        assert_eq!(outdented("      prose", 4, 4), "    ");
        assert_eq!(outdented("prose", 4, 4), "");
    }

    /// Tab over whole lines gives each its own step, an item its marker's width, and leaves an
    /// empty line and an org heading as they are.
    #[test]
    fn tab_over_lines_steps_each_by_its_own() {
        assert_eq!(
            indented("  - b", Syntax::Markdown, false).as_deref(),
            Some("    ")
        );
        assert_eq!(
            indented("1. a", Syntax::Markdown, false).as_deref(),
            Some("   ")
        );
        assert_eq!(
            indented("prose", Syntax::Markdown, false).as_deref(),
            Some("\t")
        );
        assert_eq!(indented("", Syntax::Markdown, false), None);
        assert_eq!(indented("* heading", Syntax::Org, false), None);
        assert_eq!(
            indented("* item", Syntax::Markdown, false).as_deref(),
            Some("  ")
        );
    }

    /// An item is indented from anywhere on its line, whatever is written after the marker;
    /// prose is still the view's own key.
    #[test]
    fn a_line_with_text_on_it_indents_all_the_same() {
        assert_eq!(list_indent("- item", false).as_deref(), Some("  "));
        assert_eq!(list_indent("1. first", false).as_deref(), Some("   "));
        assert_eq!(list_indent("- [x] done", false).as_deref(), Some("  "));
        assert_eq!(list_indent("> quoted", false).as_deref(), Some("  "));
        assert_eq!(
            list_indent("  - nested", false).as_deref(),
            Some("  "),
            "its parent's width, not its own indent"
        );
        for line in ["", "    ", "plain text", "-no space", "# Head"] {
            assert_eq!(list_indent(line, false), None, "{line:?}");
        }
    }

    #[test]
    fn a_task_item_starts_unchecked() {
        assert_eq!(inserts("- [ ] todo"), "- [ ] ");
        assert_eq!(inserts("- [x] done"), "- [ ] ");
        assert_eq!(inserts("- [X] done"), "- [ ] ");
        assert_eq!(inserts("- [/] doing"), "- [ ] ");
    }

    #[test]
    fn an_empty_item_ends_the_list() {
        for line in ["- ", "1. ", "- [ ] ", "- [x]", "> ", "  * "] {
            assert_eq!(
                continuation(line, Syntax::Markdown),
                Some(Continue::Unlist),
                "{line:?}"
            );
        }
    }

    #[test]
    fn prose_is_left_alone() {
        for line in [
            "",
            "plain text",
            "-no space",
            "1.no space",
            "#tag",
            "# Head",
        ] {
            assert_eq!(continuation(line, Syntax::Markdown), None, "{line:?}");
        }
    }

    /// Org's lists carry on as a note's do, but for what org reads otherwise: a `*` at the start
    /// of a line is a heading, `>` no quote, and `[-]` its box under way.
    #[test]
    fn an_org_list_carries_on_by_orgs_rules() {
        let org = |line| continuation(line, Syntax::Org);
        let inserts = |line| match org(line) {
            Some(Continue::Insert(s)) => s,
            other => panic!("{line:?} gave {other:?}"),
        };
        assert_eq!(inserts("- item"), "- ");
        assert_eq!(inserts("+ item"), "+ ");
        assert_eq!(inserts("  * item"), "  * ", "an indented star is a bullet");
        assert_eq!(inserts("1) first"), "2) ");
        assert_eq!(inserts("- [X] done"), "- [ ] ");
        assert_eq!(inserts("- [-] doing"), "- [ ] ");
        assert_eq!(org("- [ ] "), Some(Continue::Unlist));
        for line in ["* Heading", "** TODO Task", "> quoted", "#+TITLE: x"] {
            assert_eq!(org(line), None, "{line:?}");
        }
    }

    #[test]
    fn a_bracket_closes_itself_only_where_it_makes_sense() {
        assert_eq!(pair('(', None, false), Pair::Insert('(', ')'));
        assert_eq!(pair('[', Some(' '), false), Pair::Insert('[', ']'));
        assert_eq!(pair('{', Some(')'), false), Pair::Insert('{', '}'));
        assert_eq!(
            pair('(', Some('a'), false),
            Pair::Plain,
            "not before a word"
        );
        assert_eq!(pair(')', Some(')'), false), Pair::StepOver);
        assert_eq!(pair(')', Some('a'), false), Pair::Plain);
        assert_eq!(pair('*', None, false), Pair::Plain, "emphasis never pairs");
    }

    #[test]
    fn a_selection_gets_wrapped() {
        assert_eq!(pair('(', None, true), Pair::Wrap('(', ')'));
        assert_eq!(pair(')', None, true), Pair::Wrap('(', ')'));
        assert_eq!(pair('*', None, true), Pair::Wrap('*', '*'));
        assert_eq!(pair('`', None, true), Pair::Wrap('`', '`'));
        assert_eq!(pair('q', None, true), Pair::Plain);
    }

    #[test]
    fn backspace_takes_an_empty_pair_whole() {
        assert!(deletes_pair('(', Some(')')));
        assert!(!deletes_pair('(', Some('x')));
        assert!(!deletes_pair('(', None));
        assert!(!deletes_pair('x', Some(')')));
    }

    #[test]
    fn a_fence_closes_itself_only_while_it_is_unmatched() {
        let closes = |line| closing_fence("", line, "\nprose\n");
        assert_eq!(closes("```").as_deref(), Some("```"));
        assert_eq!(closes("```rust").as_deref(), Some("```"));
        assert_eq!(
            closes("  ```").as_deref(),
            Some("```"),
            "an indented fence too"
        );
        assert_eq!(
            closes("~~~py").as_deref(),
            Some("~~~"),
            "tildes close tildes"
        );
        assert_eq!(
            closes("````").as_deref(),
            Some("````"),
            "a longer run in kind"
        );
        assert_eq!(
            closing_fence("", "```", "\ncode\n```\n"),
            None,
            "a closer below already matches it"
        );
        assert_eq!(
            closing_fence("", "```", "\ncode\n```\nmore\n```py\n").as_deref(),
            Some("```"),
            "two below means the next one is this block's opener again"
        );
        assert_eq!(
            closing_fence("", "````", "\n```\n").as_deref(),
            Some("````"),
            "a shorter run does not close it"
        );
        for line in ["prose", "``", "```rust extra", "```a`b"] {
            assert_eq!(closes(line), None, "{line:?}");
        }
    }

    /// A fence typed under an open block closes it, or is code in it, and gets no closer.
    #[test]
    fn a_closing_fence_is_not_closed_again() {
        assert_eq!(closing_fence("```\ncode\n", "```", "\n"), None);
        assert_eq!(closing_fence("```py\ncode\n", "```", "\n\n```\n"), None);
        assert_eq!(
            closing_fence("~~~\n", "```", "\n"),
            None,
            "backticks in a tilde block are code"
        );
        assert_eq!(
            closing_fence("```\na\n```\n\n", "```", "\n").as_deref(),
            Some("```"),
            "a block closed above leaves this one opening"
        );
    }
}

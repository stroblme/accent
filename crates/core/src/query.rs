//! What a search query says (user decisions 2026-11-03, 2026-11-29): one text, found as typed, and
//! qualifiers that narrow the files it is looked for in.
//!
//! Every token that is no qualifier is part of the text, punctuation and all, in the order typed
//! with one space between them, so `quantum #reading circuit` looks for `quantum circuit` in the
//! files tagged `reading`. A `-` leaves out what a qualifier names, or a quoted text
//! (`-"foo bar"`), and before anything else it is text (`--force`, `a - b`). Qualifier names are
//! read in any case, and a name this does not know is text (`std::vec`, `TODO:`, `http://…`),
//! while one it knows with nothing after it yet (`tag:` as it is typed) is passed over. A known
//! name with a value it cannot read is an error that says what it takes. A quoted token is text
//! whatever it says, its quotes taken off, which is how a text that reads as a qualifier is looked
//! for (`"#include"`).

use crate::markdown::is_tag_char;
use crate::path::{FileType, file_type, is_notebook, is_org};
use crate::{Error, Result};
use chrono::{DateTime, Duration, NaiveDate, TimeZone};
use serde::{Deserialize, Serialize};

/// A query once read: what the text has to hold, and what the files holding it have to be.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Query {
    /// The text the files hold, as one: every token that is no qualifier, in order, with one space
    /// between them. Empty for a query of qualifiers alone.
    pub text: String,
    pub filters: Vec<Filter>,
}

/// One qualifier, or one text left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
    /// Written with a `-`: the files it names are the ones left out.
    pub not: bool,
    pub on: On,
}

/// What a [`Filter`] narrows by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum On {
    /// A text the file holds, as `-"quoted"` names one.
    Term(String),
    /// Any of these tags, as written without their `#`, or a tag nested under one (`a` takes `a/b`).
    Tag(Vec<String>),
    /// A piece of the file's vault path.
    Path(String),
    Kind(Vec<Doc>),
    /// The files linking to the one this link target names, or waiting for it if nothing does.
    Links(String),
    /// The files the one this link target names links to.
    LinkedFrom(String),
    /// A note holding a link to a PDF's highlight, or a PDF one points into.
    Highlights,
    /// Modified in `[lo, hi)`, in nanoseconds since the epoch as the index counts a file's time.
    Modified {
        lo: i64,
        hi: i64,
    },
}

/// What `kind:` tells apart, and what the index keeps for every file (`files.doc`, 0 for a folder,
/// a conflict copy or a name none of these is).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Doc {
    /// Markdown and org.
    Note = 1,
    Pdf = 2,
    /// A draw.io diagram, named as one or an `.xml` whose bytes say so.
    Diagram = 3,
    /// A Jupyter notebook, or a `.py` marimo wrote.
    Notebook = 4,
    Code = 5,
    /// Plain text, and the tables and configuration files that are text to read.
    Text = 6,
    Image = 7,
}

impl Doc {
    pub const ALL: [Doc; 7] = [
        Doc::Note,
        Doc::Pdf,
        Doc::Diagram,
        Doc::Notebook,
        Doc::Code,
        Doc::Text,
        Doc::Image,
    ];

    /// The word `kind:` takes for it.
    pub fn name(self) -> &'static str {
        match self {
            Doc::Note => "note",
            Doc::Pdf => "pdf",
            Doc::Diagram => "diagram",
            Doc::Notebook => "notebook",
            Doc::Code => "code",
            Doc::Text => "text",
            Doc::Image => "image",
        }
    }

    pub fn as_i64(self) -> i64 {
        self as i64
    }

    /// What `files.doc` holds back as a kind, `None` for 0.
    pub fn from_i64(v: i64) -> Option<Doc> {
        Doc::ALL.into_iter().find(|d| d.as_i64() == v)
    }

    /// What `rel` is by its name alone: a `.py` is code and an `.xml` text until the index has
    /// read them ([`crate::path::holds_notebook`], [`crate::path::holds_diagram`]).
    pub fn named(rel: &str) -> Option<Doc> {
        if is_org(rel) {
            return Some(Doc::Note);
        }
        if is_notebook(rel) {
            return Some(Doc::Notebook);
        }
        Some(match file_type(rel) {
            FileType::Note => Doc::Note,
            FileType::Pdf => Doc::Pdf,
            FileType::Diagram => Doc::Diagram,
            FileType::Image => Doc::Image,
            FileType::Code => Doc::Code,
            FileType::Table | FileType::Config | FileType::Text => Doc::Text,
            FileType::Other => return None,
        })
    }
}

/// The qualifier names, as a query writes them.
const NAMES: [&str; 7] = [
    "tag",
    "path",
    "kind",
    "links",
    "linked-from",
    "has",
    "modified",
];

/// Read `q`, telling the dates `modified:` names by `now` and its zone.
pub fn parse<Tz: TimeZone>(q: &str, now: &DateTime<Tz>) -> Result<Query> {
    let mut out = Query::default();
    let mut text: Vec<String> = Vec::new();
    for token in tokens(q) {
        if let Some(piece) = token.piece() {
            text.push(piece);
            continue;
        }
        let on = match class(&token) {
            Class::Text if token.text.is_empty() => continue,
            Class::Text => On::Term(token.text),
            Class::Tag(tag) => On::Tag(vec![tag]),
            Class::Named(name, value) => match qualifier(name, &value, now)? {
                Some(on) => on,
                None => continue,
            },
        };
        out.filters.push(Filter { not: token.not, on });
    }
    out.text = text.join(" ");
    Ok(out)
}

/// The text `q` looks for, whatever its qualifiers say and whether or not they can be read: what
/// a row's further matches are found by.
pub fn free_text(q: &str) -> String {
    let pieces: Vec<String> = tokens(q).iter().filter_map(Token::piece).collect();
    pieces.join(" ")
}

/// One whitespace-separated token of a query.
#[derive(Debug, Default)]
struct Token {
    /// Written with a `-` before it, which `text` leaves out.
    not: bool,
    /// As typed, but for a quoted token's quotes and a quoted qualifier value's, the spaces inside
    /// those made single.
    text: String,
    /// It opened with a quote, so it is text whatever it says.
    quoted: bool,
}

impl Token {
    /// What the token adds to the query's text, `None` where it is a qualifier or a quoted text
    /// left out: a quoted one its inside, any other one as typed, its `-` with it.
    fn piece(&self) -> Option<String> {
        match (class(self), self.quoted, self.not) {
            (Class::Text, true, true) => None,
            (Class::Text, true, false) => (!self.text.is_empty()).then(|| self.text.clone()),
            (Class::Text, false, true) => Some(format!("-{}", self.text)),
            (Class::Text, false, false) => Some(self.text.clone()),
            _ => None,
        }
    }
}

/// Cut `q` at whitespace. A token that opens with a quote is held together up to its closing quote
/// or the end of the query, and so is a qualifier's quoted value (`path:"My Folder"`) or one in a
/// wikilink's brackets that close (`links:[[My Note]]`); a quote or a bracket anywhere else is a
/// character like any other, so `print("a b")` and an unclosed `[[` are text as typed.
fn tokens(q: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut rest = q;
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            return out;
        }
        let mut token = Token::default();
        // A `-` alone is text, which the token's own text then starts with.
        if let Some(after) = rest.strip_prefix('-')
            && after.starts_with(|c: char| !c.is_whitespace())
        {
            token.not = true;
            rest = after;
        }
        if let Some(after) = rest.strip_prefix('"') {
            let (inside, after) = quoted(after);
            (token.quoted, token.text, rest) = (true, inside, after);
        } else if let Some((name, value)) = rest.split_once(':')
            && name_of(name).is_some()
            && !name.contains(char::is_whitespace)
        {
            let at = name.len() + 1;
            if let Some(after) = value.strip_prefix('"') {
                let (inside, after) = quoted(after);
                (token.text, rest) = (format!("{name}:{inside}"), after);
            } else if value.starts_with("[[")
                && let Some(end) = value.find("]]")
            {
                (token.text, rest) = (rest[..at + end + 2].to_string(), &value[end + 2..]);
            }
        }
        // What follows up to the next whitespace is the token's too, as typed.
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        token.text.push_str(&rest[..end]);
        rest = &rest[end..];
        out.push(token);
    }
}

/// What a quote encloses, up to its closing quote or the end of `s`, its spaces made single, and
/// what follows the closing quote.
fn quoted(s: &str) -> (String, &str) {
    let (inside, after) = s.split_once('"').unwrap_or((s, ""));
    (
        inside.split_whitespace().collect::<Vec<_>>().join(" "),
        after,
    )
}

/// What a token is before its value is read.
enum Class {
    Text,
    Tag(String),
    /// A known qualifier's name, lower-cased, and its value.
    Named(&'static str, String),
}

fn class(token: &Token) -> Class {
    let text = &token.text;
    if !token.quoted {
        if let Some((name, value)) = text.split_once(':')
            && let Some(name) = name_of(name)
        {
            return Class::Named(name, value.to_string());
        }
        if let Some(tag) = text.strip_prefix('#')
            && is_tag(tag)
        {
            return Class::Tag(tag.to_string());
        }
    }
    Class::Text
}

/// The qualifier `name` is, in any case.
fn name_of(name: &str) -> Option<&'static str> {
    NAMES.iter().find(|n| n.eq_ignore_ascii_case(name)).copied()
}

/// Whether `tag` is a tag's name as a note writes one after its `#` (`markdown::frontmatter`).
fn is_tag(tag: &str) -> bool {
    !tag.is_empty() && tag.chars().all(is_tag_char) && !tag.bytes().all(|b| b.is_ascii_digit())
}

/// The filter a known qualifier names, `None` while its value is still empty.
fn qualifier<Tz: TimeZone>(name: &str, value: &str, now: &DateTime<Tz>) -> Result<Option<On>> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    let wrong = |what: &str| Err(Error::Invalid(format!("{name}:{value} {what}")));
    let list = || value.split(',').map(str::trim).filter(|v| !v.is_empty());
    Ok(Some(match name {
        "tag" => {
            let tags: Vec<String> = list()
                .map(|t| t.trim_start_matches('#').to_string())
                .filter(|t| !t.is_empty())
                .collect();
            if !tags.iter().all(|t| is_tag(t)) {
                return wrong("is not a tag. A tag is letters, digits, _, - and /.");
            }
            match tags.is_empty() {
                true => return Ok(None),
                false => On::Tag(tags),
            }
        }
        "path" => On::Path(value.to_string()),
        "kind" => match list().map(doc).collect::<Option<Vec<Doc>>>() {
            Some(docs) if !docs.is_empty() => On::Kind(docs),
            Some(_) => return Ok(None),
            None => {
                return wrong(
                    "is not a kind. Use note, pdf, diagram, notebook, code, text or image.",
                );
            }
        },
        "links" | "linked-from" => {
            let target = link_target(value);
            if target.is_empty() {
                return Ok(None);
            }
            match name {
                "links" => On::Links(target),
                _ => On::LinkedFrom(target),
            }
        }
        "has" => match "highlights".starts_with(&value.to_ascii_lowercase()) {
            true => On::Highlights,
            false => return wrong("is not something a file has. Use has:highlights."),
        },
        "modified" => match modified(value, now) {
            Some((lo, hi)) => On::Modified { lo, hi },
            None => return wrong("is not a date. Use 7d, 2w, 12h or 2026-10-01."),
        },
        _ => unreachable!("{name} is in NAMES"),
    }))
}

/// The kind `v` names, whole or by a beginning only it has (`pd`).
fn doc(v: &str) -> Option<Doc> {
    let v = v.to_ascii_lowercase();
    if let Some(doc) = Doc::ALL.into_iter().find(|d| d.name() == v) {
        return Some(doc);
    }
    let mut starting = Doc::ALL.into_iter().filter(|d| d.name().starts_with(&v));
    match (starting.next(), starting.next()) {
        (Some(doc), None) => Some(doc),
        _ => None,
    }
}

/// The file a `links:` value names, as a link writes it: `Note`, `[[My Note]]`, `[[n|alias]]`,
/// `dir/n.md`, a `#heading` after it read past.
fn link_target(v: &str) -> String {
    let v = v.trim_start_matches("[[").trim_end_matches("]]");
    let v = v.split('|').next().unwrap_or(v);
    let v = v.split('#').next().unwrap_or(v);
    v.trim().to_string()
}

/// `modified:`'s value as nanoseconds `[lo, hi)`. A date is the local day; `7d` (also `h` and `w`)
/// is that long before `now`. Later is greater, so `>7d` and a bare `7d` are the last seven days,
/// `<7d` before them, `<2026-10-01` before that day, `2026-10-01..2026-10-15` both days and those
/// between.
fn modified<Tz: TimeZone>(v: &str, now: &DateTime<Tz>) -> Option<(i64, i64)> {
    let (op, rest) = [">=", "<=", ">", "<"]
        .into_iter()
        .find_map(|op| v.strip_prefix(op).map(|rest| (op, rest)))
        .unwrap_or(("", v));
    if op.is_empty()
        && let Some((from, to)) = rest.split_once("..")
    {
        return Some((day(from, now)?.0, day(to, now)?.1));
    }
    if let Some(at) = ago(rest, now) {
        return Some(match op {
            "<" | "<=" => (i64::MIN, at),
            _ => (at, i64::MAX),
        });
    }
    let (start, end) = day(rest, now)?;
    Some(match op {
        "" => (start, end),
        ">" => (end, i64::MAX),
        ">=" => (start, i64::MAX),
        "<" => (i64::MIN, start),
        _ => (i64::MIN, end),
    })
}

/// `12h`, `7d` or `2w` before `now`.
fn ago<Tz: TimeZone>(v: &str, now: &DateTime<Tz>) -> Option<i64> {
    let unit = v.chars().last()?;
    let n: i64 = v[..v.len() - unit.len_utf8()].parse().ok()?;
    let span = match unit.to_ascii_lowercase() {
        'h' => Duration::try_hours(n)?,
        'd' => Duration::try_days(n)?,
        'w' => Duration::try_weeks(n)?,
        _ => return None,
    };
    Some(nanos(&now.clone().checked_sub_signed(span)?))
}

/// Where the day `v` (`2026-10-01`) starts and the next one does, in `now`'s zone.
fn day<Tz: TimeZone>(v: &str, now: &DateTime<Tz>) -> Option<(i64, i64)> {
    let date = NaiveDate::parse_from_str(v.trim(), "%Y-%m-%d").ok()?;
    let midnight = |date: NaiveDate| {
        let start = date.and_hms_opt(0, 0, 0)?;
        // A zone whose clocks skip midnight starts that day an hour later.
        let local = now.timezone().from_local_datetime(&start).earliest();
        let local = local.or_else(|| {
            let later = start + Duration::hours(1);
            now.timezone().from_local_datetime(&later).earliest()
        })?;
        Some(nanos(&local))
    };
    Some((midnight(date)?, midnight(date.succ_opt()?)?))
}

fn nanos<Tz: TimeZone>(at: &DateTime<Tz>) -> i64 {
    at.timestamp_nanos_opt().unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    /// 2026-11-03 12:00 at UTC+1.
    fn now() -> DateTime<FixedOffset> {
        let zone = FixedOffset::east_opt(3600).unwrap();
        zone.with_ymd_and_hms(2026, 11, 3, 12, 0, 0).unwrap()
    }

    fn read(q: &str) -> Query {
        parse(q, &now()).unwrap()
    }

    fn only(q: &str) -> (bool, On) {
        let q = read(q);
        assert!(q.text.is_empty(), "{q:?}");
        assert_eq!(q.filters.len(), 1, "{q:?}");
        let f = q.filters.into_iter().next().unwrap();
        (f.not, f.on)
    }

    fn error(q: &str) -> String {
        match parse(q, &now()) {
            Err(Error::Invalid(why)) => why,
            other => panic!("{q}: {other:?}"),
        }
    }

    /// Local midnight of a day in November 2026, in nanoseconds.
    fn midnight(day: u32) -> i64 {
        let zone = FixedOffset::east_opt(3600).unwrap();
        let at = zone.with_ymd_and_hms(2026, 11, day, 0, 0, 0).unwrap();
        at.timestamp_nanos_opt().unwrap()
    }

    /// Every token that is no qualifier is the text, as typed and in order, punctuation and all
    /// (user decision 2026-11-29), with one space where any run of them stood.
    #[test]
    fn the_text_is_every_other_token_as_typed() {
        assert_eq!(read("foo bar").text, "foo bar");
        assert_eq!(read("  foo   bar ").text, "foo bar");
        assert_eq!(read("\"a  b\" c").text, "a b c");
        let q = read("quantum #reading circuit");
        assert_eq!(q.text, "quantum circuit");
        assert_eq!(q.filters[0].on, On::Tag(vec!["reading".into()]));
        for q in [
            "a - b",
            "->",
            "- [ ]",
            "[[Experiment Noise",
            "print(\"a b\")",
            "C# 5\"",
        ] {
            assert_eq!(read(q).text, q, "{q}");
            assert!(read(q).filters.is_empty(), "{q}");
        }
        // An unclosed wikilink holds nothing together, so a qualifier after it is still one.
        let q = read("[[a #t");
        assert_eq!((q.text.as_str(), q.filters.len()), ("[[a", 1));
        assert!(read("").text.is_empty() && read("").filters.is_empty());
    }

    #[test]
    fn tags_are_hashes_or_tag_qualifiers() {
        let tag = |q: &str| only(q);
        assert_eq!(tag("#a"), (false, On::Tag(vec!["a".into()])));
        assert_eq!(
            tag("tag:#a,b"),
            (false, On::Tag(vec!["a".into(), "b".into()]))
        );
        assert_eq!(tag("TAG:x/y"), (false, On::Tag(vec!["x/y".into()])));
        assert_eq!(tag("-#a"), (true, On::Tag(vec!["a".into()])));
        let q = read("#a foo");
        assert_eq!(q.text, "foo");
        assert_eq!(q.filters[0].on, On::Tag(vec!["a".into()]));
        // Not a tag a note could write, so text to look for.
        assert_eq!(read("#123").text, "#123");
        assert_eq!(read("#").text, "#");
        assert!(error("tag:c++").starts_with("tag:c++ is not a tag"));
    }

    #[test]
    fn path_kind_and_links_read_their_values() {
        assert_eq!(
            only("path:\"My Folder\""),
            (false, On::Path("My Folder".into()))
        );
        assert_eq!(only("kind:pd"), (false, On::Kind(vec![Doc::Pdf])));
        assert_eq!(
            only("kind:note,NOTEBOOK"),
            (false, On::Kind(vec![Doc::Note, Doc::Notebook]))
        );
        assert!(error("kind:pfd").starts_with("kind:pfd is not a kind. Use note, pdf"));
        // Note and notebook both start so.
        assert!(error("kind:no").contains("is not a kind"));
        assert_eq!(only("links:[[Note]]"), (false, On::Links("Note".into())));
        assert_eq!(
            only("links:[[My Note]]"),
            (false, On::Links("My Note".into()))
        );
        assert_eq!(
            only("links:\"My Note#Part|see\""),
            (false, On::Links("My Note".into()))
        );
        assert_eq!(
            only("linked-from:Note"),
            (false, On::LinkedFrom("Note".into()))
        );
        assert_eq!(only("has:highlights"), (false, On::Highlights));
        assert_eq!(only("-has:high"), (true, On::Highlights));
        assert!(error("has:pages").contains("has:highlights"));
    }

    #[test]
    fn modified_takes_ages_days_and_ranges() {
        let span = |q: &str| match only(q) {
            (false, On::Modified { lo, hi }) => (lo, hi),
            other => panic!("{q}: {other:?}"),
        };
        let week = now().timestamp_nanos_opt().unwrap() - 7 * 86_400 * 1_000_000_000;
        assert_eq!(span("modified:>7d"), (week, i64::MAX));
        assert_eq!(span("modified:7d"), (week, i64::MAX));
        assert_eq!(span("modified:1w"), (week, i64::MAX));
        assert_eq!(span("modified:<7d"), (i64::MIN, week));
        assert_eq!(span("modified:2026-11-02"), (midnight(2), midnight(3)));
        assert_eq!(span("modified:<2026-11-02"), (i64::MIN, midnight(2)));
        assert_eq!(span("modified:<=2026-11-02"), (i64::MIN, midnight(3)));
        assert_eq!(span("modified:>2026-11-02"), (midnight(3), i64::MAX));
        assert_eq!(span("modified:>=2026-11-02"), (midnight(2), i64::MAX));
        assert_eq!(
            span("modified:2026-11-01..2026-11-04"),
            (midnight(1), midnight(5))
        );
        assert!(error("modified:>7x").starts_with("modified:>7x is not a date"));
        assert!(error("modified:2026-13-01").contains("is not a date"));
    }

    /// A `-` leaves out a qualifier or a quoted text, and is text before anything else.
    #[test]
    fn negation_and_what_stays_text() {
        assert_eq!(only("-\"a b\""), (true, On::Term("a b".into())));
        assert_eq!(only("-path:x"), (true, On::Path("x".into())));
        for q in ["-word", "--force", "a - b", "-"] {
            let read = read(q);
            assert!(read.filters.is_empty(), "{q}: {read:?}");
            assert_eq!(read.text, q, "{q}");
        }
        // A qualifier still being typed narrows nothing yet, and is no text either.
        assert_eq!(read("tag:"), Query::default());
        assert_eq!(read("-tag:"), Query::default());
        assert_eq!(read("kind:pdf,"), read("kind:pdf"));
        for q in ["foo:bar", "http://x", "a-b", "std::vec", "TODO:"] {
            let read = read(q);
            assert!(read.filters.is_empty(), "{q}: {read:?}");
            assert_eq!(read.text, q, "{q}");
        }
        // Quotes make a qualifier's look text, and are taken off it.
        assert_eq!(read("\"tag:x\"").text, "tag:x");
        assert_eq!(read("\"#include\" <stdio.h>").text, "#include <stdio.h>");
        assert_eq!(read("-\"\" \"\""), Query::default());
    }

    #[test]
    fn free_text_is_the_text_whatever_the_qualifiers_say() {
        assert_eq!(
            free_text("kind:pfd foo -bar \"a b\" #t -\"c\""),
            "foo -bar a b"
        );
    }

    #[test]
    fn a_file_is_one_kind_by_its_name() {
        let kind = |rel: &str| Doc::named(rel).map(Doc::name);
        assert_eq!(kind("a/n.md"), Some("note"));
        assert_eq!(kind("n.org"), Some("note"));
        assert_eq!(kind("p.PDF"), Some("pdf"));
        assert_eq!(kind("f.drawio"), Some("diagram"));
        assert_eq!(kind("a.ipynb"), Some("notebook"));
        assert_eq!(kind("m.py"), Some("code"));
        assert_eq!(kind("t.csv"), Some("text"));
        assert_eq!(kind("c.toml"), Some("text"));
        assert_eq!(kind("plot.xml"), Some("text"));
        assert_eq!(kind("README"), Some("text"));
        assert_eq!(kind("i.png"), Some("image"));
        assert_eq!(kind("a.zip"), None);
    }
}

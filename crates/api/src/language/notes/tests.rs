use super::pure::*;
use super::*;
use accent_core::fuzzy;

/// A tag is typed in the front matter's `tags:` list as one of its items, in either form; a
/// block item is one tag whatever commas it holds, as YAML reads it.
#[test]
fn a_front_matter_tag_is_an_item_of_the_tags_list() {
    fn at(text: &str) -> Option<(&str, bool)> {
        front_tag(text, text.len()).map(|(start, flow)| (&text[start..], flow))
    }
    assert_eq!(at("---\ntags: [a, b"), Some(("b", true)));
    assert_eq!(at("---\ntags: [ab"), Some(("ab", true)));
    assert_eq!(at("---\ntags: [a]"), None, "the list is closed");
    assert_eq!(
        at("---\ntags:\n  - a\n  - People/A, Peo"),
        Some(("People/A, Peo", false))
    );
    assert_eq!(at("---\ntags:\n- a\n- b"), Some(("b", false)));
    assert_eq!(at("---\naliases:\n  - b"), None, "another key's list");
    assert_eq!(
        at("---\ntags: [a]\n---\ntags: [b"),
        None,
        "past the front matter"
    );
    assert_eq!(at("tags: [b"), None, "no front matter");
    assert_eq!(yaml_item("People/A", true), "People/A");
    assert_eq!(yaml_item("a, b", true), "\"a, b\"");
    assert_eq!(yaml_item("a, b", false), "a, b");
}

/// Tag completion lists the tags of the notes most like this one first, then the rest by use,
/// in the body and in the front matter's `tags:` list alike, where an item is written without
/// a `#`. A note like no other keeps the order by use. Something is typed, since before that the
/// tags of the notes changed last lead, which here are all of them.
#[test]
fn tag_completion_puts_the_tags_of_similar_notes_first() {
    let vault = tempfile::tempdir().unwrap();
    for (rel, text) in [
        ("q1.md", "Transmon qubit readout drifted. #hardware"),
        (
            "q2.md",
            "Transmon qubit coherence under flux noise. #hardware #lab",
        ),
        ("b1.md", "Sourdough bread wants a starter. #cooking"),
        ("m1.md", "Budget meeting. #admin"),
        ("m2.md", "Schedule meeting. #admin"),
        ("m3.md", "Budget and schedule. #admin"),
        (
            "a.md",
            "---\ntags: [lab, \n---\nThe transmon qubit lost coherence; see #\n",
        ),
        (
            "c.md",
            "---\ntags:\n  - lab\n  - \n---\nTransmon qubit readout and coherence.\n",
        ),
        ("d.md", "Zebra quokka #\n"),
    ] {
        std::fs::write(vault.path().join(rel), text).unwrap();
    }
    let cache = tempfile::tempdir().unwrap();
    let db = cache.path().join("i.db");
    Index::open(&db)
        .unwrap()
        .reconcile(vault.path(), |_| {})
        .unwrap();
    let notes = Notes::open_at(
        vault.path().to_path_buf(),
        &db,
        std::sync::mpsc::channel().0,
        Arc::new(Ignored::new(vault.path().to_path_buf())),
        Arc::default(),
    )
    .unwrap();
    // An `a` typed after each, in the editor so the index holds no tag `a`.
    for (rel, text) in [
        (
            "a.md",
            "---\ntags: [lab, a\n---\nThe transmon qubit lost coherence; see #a\n",
        ),
        (
            "c.md",
            "---\ntags:\n  - lab\n  - a\n---\nTransmon qubit readout and coherence.\n",
        ),
        ("d.md", "Zebra quokka #a\n"),
    ] {
        locked(&notes.docs).insert(rel.to_string(), text.to_string());
    }
    let first = |rel: &str, line, character| {
        let items = notes
            .completion(rel, Pos { line, character })
            .unwrap()
            .items;
        items.first().map(|i| i.insert.clone())
    };
    assert_eq!(first("a.md", 3, 41).as_deref(), Some("#hardware"));
    assert_eq!(first("a.md", 1, 13).as_deref(), Some("hardware"));
    assert_eq!(first("c.md", 3, 5).as_deref(), Some("hardware"));
    assert_eq!(first("d.md", 0, 15).as_deref(), Some("#admin"));
}

/// `[[` and `#` rank as Go to File does: the files the window used lead their tier, the latest
/// first, and before anything is typed the files changed last follow them; `#` lists the tags
/// those notes carry first. The note being written is offered nowhere.
#[test]
fn link_and_tag_completion_put_what_was_used_lately_first() {
    let vault = tempfile::tempdir().unwrap();
    // Changed an hour apart, `note-b.md` last.
    let now = std::time::SystemTime::now();
    for (hours, rel, text) in [
        (5, "x.md", "# X\n"),
        (4, "note-a.md", "#alpha\n"),
        (3, "zz/note-c.md", "#gamma\n"),
        (
            2,
            "a.md",
            "[[x]]\n[[note-a]]\nsee #\n#delta\n![[x]]\n[t](x.md)\n",
        ),
        (1, "note-b.md", "#beta\n"),
    ] {
        let path = vault.path().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(now - std::time::Duration::from_secs(hours * 3600))
            .unwrap();
    }
    let cache = tempfile::tempdir().unwrap();
    let db = cache.path().join("i.db");
    Index::open(&db)
        .unwrap()
        .reconcile(vault.path(), |_| {})
        .unwrap();
    let used: Arc<Mutex<Vec<String>>> = Arc::default();
    let notes = Notes::open_at(
        vault.path().to_path_buf(),
        &db,
        std::sync::mpsc::channel().0,
        Arc::new(Ignored::new(vault.path().to_path_buf())),
        used.clone(),
    )
    .unwrap();
    let rows = |line, character| -> Vec<String> {
        let answer = notes.completion("a.md", Pos { line, character }).unwrap();
        answer.items.into_iter().map(|i| i.insert).collect()
    };
    // Nothing used yet: what changed last leads, and in a vault this small that is all of it.
    assert_eq!(
        rows(0, 2),
        ["[[note-b]]", "[[note-c]]", "[[note-a]]", "[[x]]"]
    );
    *used.lock().unwrap() = vec!["a.md".into(), "zz/note-c.md".into(), "note-a.md".into()];
    assert_eq!(
        rows(0, 2),
        ["[[note-c]]", "[[note-a]]", "[[note-b]]", "[[x]]"]
    );
    // Typed, what was used leads its tier, and what changed last no longer counts.
    assert_eq!(rows(1, 4), ["[[note-c]]", "[[note-a]]", "[[note-b]]"]);
    assert_eq!(rows(2, 5)[..3], ["#gamma", "#alpha", "#beta"]);
    // An embed and a link's destination leave the note out too.
    let (embed, path) = (rows(4, 3), rows(5, 4));
    assert!(embed.contains(&"[[x]]".to_string()) && !embed.contains(&"[[a]]".to_string()));
    assert!(path.contains(&"x.md".to_string()) && !path.contains(&"a.md".to_string()));
}

#[test]
fn context_finds_a_wikilink_or_a_tag() {
    assert_eq!(context("see [[Dee"), Some((Trigger::Wiki, 4, "Dee")));
    assert_eq!(
        context("[[Deep Work"),
        Some((Trigger::Wiki, 0, "Deep Work"))
    );
    assert_eq!(context("a [Dee"), None, "one bracket is not a wikilink");
    assert_eq!(context("[[Deep Work]] and"), None, "already closed");
    // The `#` of an anchor belongs to the link, not to a tag.
    assert_eq!(
        context("[[Note#Head"),
        Some((Trigger::Wiki, 0, "Note#Head"))
    );

    assert_eq!(
        context("note about #area/"),
        Some((Trigger::Tag, 11, "area/"))
    );
    assert_eq!(context("a #"), Some((Trigger::Tag, 2, "")), "just opened");
    assert_eq!(context("a #area and more"), None, "whitespace ends a tag");
    for head in ["# Heading", "##", "  #", "\t### "] {
        assert_eq!(context(head), None, "{head:?} is a heading marker");
    }
}

/// A fragment asked for in its middle runs on to its end: a link's target to its `]]`, a
/// destination to its `)`, a tag over its own characters. What follows a link nothing closes
/// is prose, and a tail that would open another fragment is not this one's.
#[test]
fn a_fragment_runs_past_the_caret_to_its_end() {
    type Context = fn(&str) -> Option<(Trigger, usize, &str)>;
    let whole = |line: &str, context: Context, tag: fn(char) -> bool| {
        let caret = line.find('|').unwrap();
        let line = line.replace('|', "");
        line[..fragment_end(&line, caret, context, tag)].to_string()
    };
    let md = |line| whole(line, context, markdown::is_tag_char);
    assert_eq!(md("see [[De|ep]] x"), "see [[Deep");
    assert_eq!(md("[[No|te#Head]]"), "[[Note#Head");
    assert_eq!(md("see [[De| and more"), "see [[De", "no `]]` closes it");
    assert_eq!(md("[[De|x [[y]]"), "[[De", "the tail opens another link");
    assert_eq!(md("[t](Oth|er.md#sec) x"), "[t](Other.md#sec");
    assert_eq!(md("a #ta|g, b"), "a #tag");
    assert_eq!(md("plain te|xt"), "plain te");
    let org = |line| whole(line, org_context, org::is_tag_char);
    assert_eq!(org("* Plan :wo|rk:"), "* Plan :work");
    assert_eq!(org("[[file:a|b.org]]"), "[[file:ab.org");
}

/// Asked inside a fragment, the rows are what its text up to the caret completes and replace
/// all of it, the `]]` after it too: `[[AB|.pdf]]` offers `ABCD.md` as well as `ABC.pdf`. The
/// fragment the answer names is its text, past its `[[` or its `#`.
#[test]
fn a_completion_asked_inside_a_fragment_matches_up_to_the_caret_and_takes_all_of_it() {
    let vault = tempfile::tempdir().unwrap();
    std::fs::write(vault.path().join("Deep.md"), "# Deep\n#deep-work\n").unwrap();
    std::fs::write(vault.path().join("ABC.pdf"), "%PDF-1.4\n").unwrap();
    std::fs::write(vault.path().join("ABCD.md"), "# ABCD\n").unwrap();
    std::fs::write(
        vault.path().join("a.md"),
        "[[Deep]]\n#deep-wo\n[[AB.pdf]]\n",
    )
    .unwrap();
    let cache = tempfile::tempdir().unwrap();
    let db = cache.path().join("i.db");
    Index::open(&db)
        .unwrap()
        .reconcile(vault.path(), |_| {})
        .unwrap();
    let notes = Notes::open_at(
        vault.path().to_path_buf(),
        &db,
        std::sync::mpsc::channel().0,
        Arc::new(Ignored::new(vault.path().to_path_buf())),
        Arc::default(),
    )
    .unwrap();
    let ask = |line, character| notes.completion("a.md", Pos { line, character }).unwrap();
    let span = |start, end| Range {
        start: Pos {
            line: 0,
            character: start,
        },
        end: Pos {
            line: 0,
            character: end,
        },
    };
    let link = ask(0, 4);
    let deep = link.items.iter().find(|i| i.insert == "[[Deep]]").unwrap();
    assert_eq!(deep.replace, span(0, 8));
    assert_eq!(link.fragment, Some(span(2, 6)));
    let tag = ask(1, 3);
    let line = |r: Range| (r.start.character, r.end.character);
    assert!(tag.items.iter().any(|i| i.insert == "#deep-work"));
    assert!(tag.items.iter().all(|i| line(i.replace) == (0, 8)));
    assert_eq!(tag.fragment.map(line), Some((1, 8)));
    let pdf = ask(2, 4);
    let inserts: Vec<&str> = pdf.items.iter().map(|i| i.insert.as_str()).collect();
    assert!(inserts.contains(&"[[ABC.pdf]]") && inserts.contains(&"[[ABCD]]"));
    assert!(pdf.items.iter().all(|i| line(i.replace) == (0, 10)));
}

#[test]
fn org_context_finds_a_file_link_or_a_heading_tag() {
    assert_eq!(org_context("see [[fi"), Some((Trigger::Wiki, 4, "fi")));
    assert_eq!(org_context("[[a][b]] and"), None, "already closed");
    assert_eq!(org_context("** Plan :"), Some((Trigger::Tag, 9, "")));
    assert_eq!(org_context("* Plan :wo"), Some((Trigger::Tag, 8, "wo")));
    assert_eq!(org_context("* Plan :a:b"), Some((Trigger::Tag, 10, "b")));
    assert_eq!(org_context("#+filetags: :a:"), Some((Trigger::Tag, 15, "")));
    for head in [
        "#+FILETAGS:",
        "* Meet at 10:30",
        "Note: x",
        "- item :x",
        "*bold :x",
    ] {
        assert_eq!(org_context(head), None, "{head:?} holds no tag");
    }
}

#[test]
fn org_completes_file_links_and_tags_as_org_writes_them() {
    let vault = tempfile::tempdir().unwrap();
    std::fs::create_dir(vault.path().join("sub")).unwrap();
    std::fs::write(vault.path().join("Plan.md"), "# The plan\n#work #a/b\n").unwrap();
    std::fs::write(vault.path().join("pic.png"), "").unwrap();
    let org = "* Notes :\n[[Pl]]\n[[pi\n";
    std::fs::write(vault.path().join("sub/b.org"), org).unwrap();
    let cache = tempfile::tempdir().unwrap();
    let db = cache.path().join("i.db");
    Index::open(&db)
        .unwrap()
        .reconcile(vault.path(), |_| {})
        .unwrap();
    let notes = Notes::open_at(
        vault.path().to_path_buf(),
        &db,
        std::sync::mpsc::channel().0,
        Arc::new(Ignored::new(vault.path().to_path_buf())),
        Arc::default(),
    )
    .unwrap();
    let ask = |line, character| {
        let items = notes
            .completion("sub/b.org", Pos { line, character })
            .unwrap()
            .items;
        items
            .into_iter()
            .map(|i| (i.insert, i.replace.end.character))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        ask(1, 4),
        [("[[file:../Plan.md][The plan]]".to_string(), 6)],
        "the `]]` after the caret goes"
    );
    assert_eq!(ask(2, 4), [("[[file:../pic.png]]".to_string(), 4)]);
    assert_eq!(ask(0, 9), [("work:".to_string(), 9)], "`a/b` is no org tag");
}

#[test]
fn a_link_destination_offers_headings_and_a_line_start_tag_needs_a_letter() {
    assert_eq!(context("[A](#"), Some((Trigger::Anchor, 4, "")));
    assert_eq!(context("see [A](#Se"), Some((Trigger::Anchor, 8, "Se")));
    assert_eq!(
        context("[x](Other.md#se"),
        Some((Trigger::Anchor, 4, "se")),
        "an anchor into another note starts with its path"
    );
    // A closed link leaves the rest of the line to decide.
    assert_eq!(context("[a](#x) #ta"), Some((Trigger::Tag, 8, "ta")));
    assert_eq!(context("[[N]] #ta"), Some((Trigger::Tag, 6, "ta")));
    // A heading needs `# `, so a letter straight after a single `#` makes a tag.
    assert_eq!(context("#x"), Some((Trigger::Tag, 0, "x")));
    assert_eq!(context("##x"), None);
    assert_eq!(context("# "), None);
}

#[test]
fn an_embed_offers_files_and_a_link_destination_offers_paths() {
    assert_eq!(context("![[x"), Some((Trigger::Embed, 1, "x")));
    assert_eq!(context("see ![[sub/"), Some((Trigger::Embed, 5, "sub/")));
    assert_eq!(context("[t](Att"), Some((Trigger::Path, 4, "Att")));
    assert_eq!(context("![a]("), Some((Trigger::Path, 5, "")));
    assert_eq!(context("[t](#h"), Some((Trigger::Anchor, 4, "h")));

    // A note goes by its stem, anything else by its whole name, and both by their path.
    assert_eq!(
        link_names("sub/Beta.md"),
        ("Beta".to_string(), "sub/Beta".to_string())
    );
    assert_eq!(
        link_names("Attachments/logo.png"),
        ("logo.png".to_string(), "Attachments/logo.png".to_string())
    );
}

#[test]
fn a_hint_checks_wikilinks_by_name_and_markdown_links_by_vault_path() {
    let text = "[[Beta]] [b](../Beta%20Two.md#x) [u](https://e.com) [m](mailto:a@b.c) \
                [h](#x) [[#h]] [o](../../x.md) [r](/x.md)";
    let checked: Vec<Option<String>> = markdown::analyze(text)
        .links
        .iter()
        .map(|l| checked_target("sub/a.md", l))
        .collect();
    let want = [Some("Beta"), Some("Beta Two.md")];
    assert_eq!(checked[..2], want.map(|t| t.map(String::from)));
    // URLs, pure anchors and paths that leave the vault are not the index's to judge.
    assert!(checked[2..7].iter().all(Option::is_none), "{checked:?}");
    // A leading `/` is the vault root, as the index and the preview read it.
    assert_eq!(checked[7].as_deref(), Some("x.md"));
}

/// A note opening on its title says it once, in bold above the excerpt; a title that is not
/// the note's opening line leaves the excerpt whole.
#[test]
fn a_hover_says_the_title_once() {
    assert_eq!(
        preview("---\ntags: [x]\n---\n\n# Title\n\nBody.\n", "a.md"),
        "**Title**\n\nBody."
    );
    assert_eq!(
        preview("Intro.\n# Title\n", "a.md"),
        "**Title**\n\nIntro.\n# Title"
    );
    assert_eq!(preview("Body.\n", "sub/a.md"), "**a**\n\nBody.");
}

#[test]
fn heading_names_keep_their_order_once_each() {
    let a = markdown::analyze("# B\n## A\n#\n### B\n");
    assert_eq!(heading_names(&a.headings), ["B", "A"]);
}

/// `[[paper.pdf#` completes to the document's bookmarks, and what it inserts has to be an
/// anchor `open_target` can land on.
#[test]
fn page_links_name_a_bookmarks_page_from_one() {
    let outline = [
        ("Intro".to_string(), Some(0)),
        ("  Method  ".to_string(), Some(4)),
        ("".to_string(), Some(7)),
        ("Nowhere".to_string(), None),
    ];
    let items = page_links(&outline, "paper.pdf", Range::default());

    assert_eq!(
        items.iter().map(|i| i.label.as_str()).collect::<Vec<_>>(),
        ["Intro", "Method"],
        "a bookmark with no title or no page names nothing to go to"
    );
    assert_eq!(items[1].insert, "[[paper.pdf#page=5]]");
    assert_eq!(items[1].filter.as_deref(), Some("[[paper.pdf#Method"));
    // The anchor is the one the reader lands by: page 5 as written is index 4.
    assert_eq!(markdown::pdf_anchor("page=5"), Some((4, None)));
}

/// A second `[[` to a note that is only linked to so far offers it, spelled the way the first
/// link will reach it once it is written, behind the note that is there.
#[test]
fn a_wikilink_completes_to_a_note_not_written_yet() {
    let vault = tempfile::tempdir().unwrap();
    std::fs::write(vault.path().join("Other.md"), "# Other\n").unwrap();
    std::fs::write(vault.path().join("a.md"), "[[Nowhere/Other]]\n[[Oth\n").unwrap();
    let cache = tempfile::tempdir().unwrap();
    let db = cache.path().join("i.db");
    Index::open(&db)
        .unwrap()
        .reconcile(vault.path(), |_| {})
        .unwrap();
    let notes = Notes::open_at(
        vault.path().to_path_buf(),
        &db,
        std::sync::mpsc::channel().0,
        Arc::new(Ignored::new(vault.path().to_path_buf())),
        Arc::default(),
    )
    .unwrap();
    let caret = Pos {
        line: 1,
        character: 5,
    };
    let items = notes.completion("a.md", caret).unwrap().items;

    let rows: Vec<(&str, Option<&str>)> = items
        .iter()
        .map(|i| (i.insert.as_str(), i.detail.as_deref()))
        .collect();
    assert_eq!(
        rows,
        [
            ("[[Other]]", None),
            ("[[Nowhere/Other]]", Some("Nowhere/Other.md, not created"))
        ]
    );
}

/// An org file link's `::2` is a line of any file, past the last one the last, as org's own
/// goes to the end; `[[2]]` into the org file itself names a heading.
#[test]
fn an_org_file_links_digits_are_a_line() {
    let vault = tempfile::tempdir().unwrap();
    std::fs::write(vault.path().join("code.py"), "a\nb\nc\n").unwrap();
    let org = "[[file:code.py::2]] [[file:code.py::99]]\n* 2\n[[2]]\n";
    std::fs::write(vault.path().join("a.org"), org).unwrap();
    let cache = tempfile::tempdir().unwrap();
    let db = cache.path().join("i.db");
    Index::open(&db)
        .unwrap()
        .reconcile(vault.path(), |_| {})
        .unwrap();
    let notes = Notes::open_at(
        vault.path().to_path_buf(),
        &db,
        std::sync::mpsc::channel().0,
        Arc::new(Ignored::new(vault.path().to_path_buf())),
        Arc::default(),
    )
    .unwrap();
    let landed = |line, character| {
        let loc = notes
            .definition("a.org", Pos { line, character })
            .unwrap()
            .remove(0);
        (loc.path, loc.range.start.line, loc.anchor)
    };
    assert_eq!(landed(0, 3), ("code.py".into(), 1, None));
    assert_eq!(landed(0, 23), ("code.py".into(), 2, None));
    assert_eq!(landed(2, 2), ("a.org".into(), 1, None));
}

/// `#^id` goes to the block the id marks, from a wikilink or a markdown link, and one the
/// note does not have comes back as the anchor it missed; `#^` offers the note's ids.
#[test]
fn a_block_anchor_is_followed_and_completed() {
    let vault = tempfile::tempdir().unwrap();
    std::fs::write(
        vault.path().join("Other.md"),
        "# Other\nFirst.\nSecond. ^blk\n",
    )
    .unwrap();
    let a = "[[Other#^blk]] [x](Other.md#^BLK) [[Other#^gone]]\n[[Other#^\n[y](Other.md#^\n";
    std::fs::write(vault.path().join("a.md"), a).unwrap();
    let cache = tempfile::tempdir().unwrap();
    let db = cache.path().join("i.db");
    Index::open(&db)
        .unwrap()
        .reconcile(vault.path(), |_| {})
        .unwrap();
    let notes = Notes::open_at(
        vault.path().to_path_buf(),
        &db,
        std::sync::mpsc::channel().0,
        Arc::new(Ignored::new(vault.path().to_path_buf())),
        Arc::default(),
    )
    .unwrap();
    let at = |line, character| Pos { line, character };
    let landed = |pos| {
        let loc = notes.definition("a.md", pos).unwrap().remove(0);
        (loc.path, loc.range.start, loc.range.end, loc.anchor)
    };
    let block = ("Other.md".into(), at(1, 0), at(2, 12), None);
    assert_eq!(landed(at(0, 3)), block);
    assert_eq!(landed(at(0, 17)), block, "a markdown link, in any case");
    assert_eq!(
        landed(at(0, 38)),
        ("Other.md".into(), at(0, 0), at(0, 0), Some("^gone".into()))
    );

    let rows = |pos| -> Vec<(String, Option<String>, String)> {
        let items = notes.completion("a.md", pos).unwrap().items;
        items
            .into_iter()
            .map(|i| (i.label, i.detail, i.insert))
            .collect()
    };
    let row = |insert: &str| ("^blk".into(), Some("First.".into()), insert.into());
    assert_eq!(rows(at(1, 9)), [row("[[Other#^blk]]")]);
    assert_eq!(rows(at(2, 14)), [row("Other.md#^blk")]);
}

/// A note is a note by [`path::file_type`], so `.MD` and `.markdown` offer their headings and
/// preview on hover as `.md` does.
#[test]
fn a_note_answers_whatever_its_extension_case_or_spelling() {
    let vault = tempfile::tempdir().unwrap();
    std::fs::write(vault.path().join("Upper.MD"), "# Alpha\nUpper body.\n").unwrap();
    std::fs::write(vault.path().join("long.markdown"), "# Beta\nLong body.\n").unwrap();
    let a = "[[Upper#\n[x](long.markdown#\n[[long]]\n";
    std::fs::write(vault.path().join("a.md"), a).unwrap();
    let cache = tempfile::tempdir().unwrap();
    let db = cache.path().join("i.db");
    Index::open(&db)
        .unwrap()
        .reconcile(vault.path(), |_| {})
        .unwrap();
    let notes = Notes::open_at(
        vault.path().to_path_buf(),
        &db,
        std::sync::mpsc::channel().0,
        Arc::new(Ignored::new(vault.path().to_path_buf())),
        Arc::default(),
    )
    .unwrap();
    let at = |line, character| Pos { line, character };
    let labels = |pos| -> Vec<String> {
        let items = notes.completion("a.md", pos).unwrap().items;
        items.into_iter().map(|i| i.label).collect()
    };
    assert_eq!(labels(at(0, 8)), ["Alpha"]);
    assert_eq!(labels(at(1, 18)), ["Beta"]);
    let hover = notes.hover("a.md", at(2, 3)).unwrap().unwrap();
    assert!(hover.text.contains("Long body."), "{}", hover.text);
}

/// The paths a completion ranks are kept between keystrokes, and read again once the index
/// has been written: a note that arrives while the popup is up is offered at the next one.
#[test]
fn a_completion_reads_the_paths_again_once_the_index_changes() {
    let vault = tempfile::tempdir().unwrap();
    std::fs::write(vault.path().join("Other.md"), "# Other\n").unwrap();
    std::fs::write(vault.path().join("a.md"), "[[Oth\n").unwrap();
    let cache = tempfile::tempdir().unwrap();
    let db = cache.path().join("i.db");
    let mut writer = Index::open(&db).unwrap();
    writer.reconcile(vault.path(), |_| {}).unwrap();
    let notes = Notes::open_at(
        vault.path().to_path_buf(),
        &db,
        std::sync::mpsc::channel().0,
        Arc::new(Ignored::new(vault.path().to_path_buf())),
        Arc::default(),
    )
    .unwrap();
    let caret = Pos {
        line: 0,
        character: 5,
    };
    let labels = || -> Vec<String> {
        let items = notes.completion("a.md", caret).unwrap().items;
        items.into_iter().map(|i| i.label).collect()
    };
    assert_eq!(labels(), ["Other"]);
    assert_eq!(labels(), ["Other"], "kept, and the same");

    std::fs::write(vault.path().join("Otherwise.md"), "# Otherwise\n").unwrap();
    writer.reconcile(vault.path(), |_| {}).unwrap();
    assert_eq!(labels(), ["Other", "Otherwise"]);
}

/// Keep the extension in completion `filter` to match the ranked path.
/// Otherwise the popup drops a valid row when typing `[[Other.md`.
#[test]
fn a_typed_extension_keeps_the_note_row() {
    let vault = tempfile::tempdir().unwrap();
    std::fs::write(vault.path().join("Other.md"), "# Other\n").unwrap();
    std::fs::write(vault.path().join("a.md"), "[[Nowhere/Other]]\n[[Other.md\n").unwrap();
    let cache = tempfile::tempdir().unwrap();
    let db = cache.path().join("i.db");
    Index::open(&db)
        .unwrap()
        .reconcile(vault.path(), |_| {})
        .unwrap();
    let notes = Notes::open_at(
        vault.path().to_path_buf(),
        &db,
        std::sync::mpsc::channel().0,
        Arc::new(Ignored::new(vault.path().to_path_buf())),
        Arc::default(),
    )
    .unwrap();
    let caret = Pos {
        line: 1,
        character: 10,
    };
    let items = notes.completion("a.md", caret).unwrap().items;

    let inserts: Vec<&str> = items.iter().map(|i| i.insert.as_str()).collect();
    assert_eq!(inserts, ["[[Other]]", "[[Nowhere/Other]]"]);
    // What the popup narrows every row it is handed by.
    let kept = |filter: &str| {
        fuzzy::Query::as_typed("[[Other.md", fuzzy::Corpus::Paths)
            .score(filter)
            .is_some()
    };
    for item in &items {
        let filter = item.filter.as_deref().unwrap_or(&item.label);
        assert!(kept(filter), "the popup would drop {filter:?}");
    }
}

/// A link's destination is typed as the name reads or as the link spells it, encoded, and
/// the popup keeps the row it was offered either way.
#[test]
fn a_link_destination_row_survives_the_popup_typed_either_way() {
    let vault = tempfile::tempdir().unwrap();
    std::fs::create_dir(vault.path().join("sub")).unwrap();
    std::fs::write(vault.path().join("sub/Über Notiz.md"), "# Ü\n").unwrap();
    std::fs::write(vault.path().join("a.md"), "[t](Übe\n[t](sub/%C3%9Cb\n").unwrap();
    let cache = tempfile::tempdir().unwrap();
    let db = cache.path().join("i.db");
    Index::open(&db)
        .unwrap()
        .reconcile(vault.path(), |_| {})
        .unwrap();
    let notes = Notes::open_at(
        vault.path().to_path_buf(),
        &db,
        std::sync::mpsc::channel().0,
        Arc::new(Ignored::new(vault.path().to_path_buf())),
        Arc::default(),
    )
    .unwrap();
    for (line, character, typed) in [(0, 7, "Übe"), (1, 15, "sub/%C3%9Cb")] {
        let items = notes
            .completion("a.md", Pos { line, character })
            .unwrap()
            .items;
        assert_eq!(items[0].insert, "sub/%C3%9Cber%20Notiz.md", "{typed}");
        // What the popup narrows every row it is handed by.
        let filter = items[0].filter.as_deref().unwrap_or(&items[0].label);
        let kept = fuzzy::Query::as_typed(typed, fuzzy::Corpus::Paths)
            .score(filter)
            .is_some();
        assert!(kept, "the popup would drop {filter:?} for {typed:?}");
    }
}

/// A front matter alias is offered by its own name and writes a link to the file, spelled as
/// any `[[` completion spells it, that reads as the alias: an alias is never a link target.
#[test]
fn a_wikilink_completes_an_alias_to_its_note() {
    let vault = tempfile::tempdir().unwrap();
    std::fs::create_dir(vault.path().join("sub")).unwrap();
    std::fs::write(
        vault.path().join("sub/Real Name.md"),
        "---\naliases: [Nickname]\n---\n",
    )
    .unwrap();
    std::fs::write(vault.path().join("a.md"), "[[Nick\n").unwrap();
    let cache = tempfile::tempdir().unwrap();
    let db = cache.path().join("i.db");
    Index::open(&db)
        .unwrap()
        .reconcile(vault.path(), |_| {})
        .unwrap();
    let notes = Notes::open_at(
        vault.path().to_path_buf(),
        &db,
        std::sync::mpsc::channel().0,
        Arc::new(Ignored::new(vault.path().to_path_buf())),
        Arc::default(),
    )
    .unwrap();
    let caret = Pos {
        line: 0,
        character: 6,
    };
    let items = notes.completion("a.md", caret).unwrap().items;

    let rows: Vec<(&str, &str, Option<&str>)> = items
        .iter()
        .map(|i| (i.label.as_str(), i.insert.as_str(), i.detail.as_deref()))
        .collect();
    assert_eq!(
        rows,
        [(
            "Nickname",
            "[[Real Name|Nickname]]",
            Some("sub/Real Name.md")
        )]
    );
}

/// A second path to a file, a link into the vault, is offered by its own name and writes a link
/// by that name, which reaches the file; one named as the file is adds no row of its own.
#[test]
fn a_wikilink_completes_a_second_path_by_its_own_name() {
    let vault = tempfile::tempdir().unwrap();
    for dir in ["deep", "sub"] {
        std::fs::create_dir(vault.path().join(dir)).unwrap();
    }
    std::fs::write(vault.path().join("deep/Real Name.md"), "# Real\n").unwrap();
    let link = |target: &str, rel: &str| {
        std::os::unix::fs::symlink(target, vault.path().join(rel)).unwrap();
    };
    link("../deep/Real Name.md", "sub/short.md");
    link("deep/Real Name.md", "Real Name.md");
    std::fs::write(vault.path().join("a.md"), "[[sho\n[[Real\n").unwrap();
    let cache = tempfile::tempdir().unwrap();
    let db = cache.path().join("i.db");
    Index::open(&db)
        .unwrap()
        .reconcile(vault.path(), |_| {})
        .unwrap();
    let notes = Notes::open_at(
        vault.path().to_path_buf(),
        &db,
        std::sync::mpsc::channel().0,
        Arc::new(Ignored::new(vault.path().to_path_buf())),
        Arc::default(),
    )
    .unwrap();
    let rows = |line: u32, character: u32| -> Vec<(String, String, Option<String>)> {
        let items = notes.completion("a.md", Pos { line, character });
        (items.unwrap().items.into_iter())
            .map(|i| (i.label, i.insert, i.detail))
            .collect()
    };
    let row = |label: &str, insert: &str, detail: Option<&str>| {
        (label.into(), insert.into(), detail.map(Into::into))
    };

    assert_eq!(
        rows(0, 5),
        [row("short", "[[short]]", Some("deep/Real Name.md"))]
    );
    assert_eq!(rows(1, 6), [row("Real Name", "[[Real Name]]", None)]);
}

/// The whole `[[paper.pdf#` path: the index resolves the name, `accent_pdf` reads the outline,
/// as a host's `serve` reads it too, and what goes in is an anchor the reader can land by.
#[test]
fn a_wiki_anchor_into_a_pdf_offers_its_bookmarks() {
    let vault = tempfile::tempdir().unwrap();
    std::fs::write(vault.path().join("paper.pdf"), bookmarked_pdf()).unwrap();
    std::fs::write(vault.path().join("a.md"), "[[paper.pdf#\n").unwrap();
    let cache = tempfile::tempdir().unwrap();
    let db = cache.path().join("i.db");
    Index::open(&db)
        .unwrap()
        .reconcile(vault.path(), |_| {})
        .unwrap();

    let notes = Notes::open_at(
        vault.path().to_path_buf(),
        &db,
        std::sync::mpsc::channel().0,
        Arc::new(Ignored::new(vault.path().to_path_buf())),
        Arc::default(),
    )
    .unwrap();
    let items = notes
        .completion(
            "a.md",
            Pos {
                line: 0,
                character: 12,
            },
        )
        .unwrap()
        .items;

    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0].label, "Second");
    assert_eq!(items[0].insert, "[[paper.pdf#page=2]]");
}

/// Two blank pages and one bookmark on the second, written by hand so the test needs no
/// fixture file. `crates/core/src/pdf/tests.rs` builds a fuller document the same way.
fn bookmarked_pdf() -> Vec<u8> {
    let objs = [
        "<</Type/Catalog/Pages 2 0 R/Outlines 4 0 R>>",
        "<</Type/Pages/Kids[3 0 R 5 0 R]/Count 2>>",
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]>>",
        "<</Type/Outlines/First 6 0 R/Last 6 0 R/Count 1>>",
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]>>",
        "<</Title(Second)/Parent 4 0 R/Dest[5 0 R /XYZ 0 80 0]>>",
    ];
    let mut out = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offsets.push(out.len());
        out.push_str(&format!("{} 0 obj\n{o}\nendobj\n", i + 1));
    }
    let xref = out.len();
    out.push_str(&format!(
        "xref\n0 {}\n0000000000 65535 f \n",
        objs.len() + 1
    ));
    for off in &offsets {
        out.push_str(&format!("{off:010} 00000 n \n"));
    }
    out.push_str(&format!(
        "trailer\n<</Size {}/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n",
        objs.len() + 1
    ));
    out.into_bytes()
}

#[test]
fn symbols_nest_by_level_and_span_their_section() {
    let text = "# One\ntext\n## Two\nmore\n### Three\n# Four\n";
    let a = markdown::analyze(text);
    let syms = symbols_of(text, &a.headings);

    assert_eq!(syms.len(), 2);
    assert_eq!(syms[0].name, "One");
    assert_eq!(syms[0].selection.start.line, 0);
    assert_eq!(
        syms[0].range.end.line, 4,
        "down to the last line above Four"
    );
    let two = &syms[0].children[0];
    assert_eq!(two.name, "Two");
    assert_eq!(two.children[0].name, "Three", "a deeper heading nests");
    assert_eq!(syms[1].name, "Four");
    assert_eq!(
        syms[1].range.end.line, 6,
        "the last section runs to the end, the line after the final newline included"
    );
}

#[test]
fn folds_cover_sections_fences_and_frontmatter() {
    let text = "---\ntitle: T\n---\n# One\ntext\n```rust\nfn a() {}\n```\n## Leaf\n";
    let folds = folds_of(text, &markdown::analyze(text));

    assert!(folds.contains(&Fold {
        start_line: 0,
        end_line: 2
    }));
    assert!(folds.contains(&Fold {
        start_line: 3,
        end_line: 8
    }));
    assert!(folds.contains(&Fold {
        start_line: 5,
        end_line: 7
    }));
    assert!(
        !folds.iter().any(|f| f.start_line == 8),
        "a heading with nothing under it folds nothing"
    );
}

#[test]
fn an_org_file_outlines_and_folds_as_a_note_does() {
    let text = "#+TITLE: T\n* One\ntext\n#+begin_src sh\nls\n#+end_src\n** Two :x:\n* Three\n";
    let a = Syntax::Org.analyze(text);
    let rows: Vec<(String, usize)> = symbols_of(text, &a.headings)
        .into_iter()
        .map(|s| (s.name, s.children.len()))
        .collect();
    assert_eq!(rows, [("One".to_string(), 1), ("Three".to_string(), 0)]);
    let folds: Vec<(u32, u32)> = folds_of(text, &a)
        .into_iter()
        .map(|f| (f.start_line, f.end_line))
        .collect();
    assert_eq!(folds, [(1, 6), (3, 5)]);
}

#[test]
fn path_candidates_prefer_the_shortest_path_and_tags_keep_their_order() {
    let paths: Vec<String> = ["sub/Alphabet.md", "Alpha.md", "Beta.md"]
        .map(String::from)
        .into();

    assert_eq!(
        path_candidates(&paths, &[], "alp", "").0,
        ["Alpha.md", "sub/Alphabet.md"]
    );
    assert_eq!(
        path_candidates(&paths, &[], "sub/", "").0,
        ["sub/Alphabet.md"]
    );
    assert!(path_candidates(&paths, &[], "zzz", "").0.is_empty());
    // A typed extension still opens the name.
    let files: Vec<String> = ["b/xlogo.png", "a/deep/logo.png"].map(String::from).into();
    assert_eq!(
        path_candidates(&files, &[], "logo.p", "").0,
        ["a/deep/logo.png", "b/xlogo.png"]
    );

    // The index counts them, so the order it hands them over in is the one to keep.
    let tags = [("alpha".to_string(), 2), ("alphabet".to_string(), 1)];
    assert_eq!(tag_candidates(&tags, "alp").0, ["alpha", "alphabet"]);
    // Not only from the start: the part of a nested tag one remembers is rarely the first.
    let nested = [("a/bc".to_string(), 1), ("other".to_string(), 1)];
    assert_eq!(tag_candidates(&nested, "bc").0, ["a/bc"]);
    assert!(tag_candidates(&tags, "z").0.is_empty());
}

/// Verify matches inside names and incomplete-list reporting, which keeps
/// the popup querying beyond the initial cap.
#[test]
fn a_query_matches_anywhere_and_a_full_list_says_it_is_not_all_of_them() {
    let paths: Vec<String> = ["Rework.md", "Projects/Groundwork.md", "Beta.md"]
        .map(String::from)
        .into();

    let (hits, more) = path_candidates(&paths, &[], "work", "");
    assert_eq!(
        hits,
        ["Rework.md", "Projects/Groundwork.md"],
        "what starts with the query first, then the shortest path"
    );
    assert!(!more, "everything that matched fits");
    // Nor does it have to be contiguous, since the matcher is the palette's.
    let scattered: Vec<String> = ["a-bc.md", "Deep-Work.md"].map(String::from).into();
    assert_eq!(path_candidates(&scattered, &[], "bc", "").0, ["a-bc.md"]);
    assert_eq!(
        path_candidates(&scattered, &[], "dpwk", "").0,
        ["Deep-Work.md"]
    );

    let many: Vec<String> = (0..COMPLETIONS + 5)
        .map(|n| format!("Note{n}.md"))
        .collect();
    let (hits, more) = path_candidates(&many, &[], "note", "");
    assert_eq!(hits.len(), COMPLETIONS);
    assert!(more, "the popup has to ask again as the word grows");
}

/// A link climbing out of the vault names the absolute path it reaches, not the vault path
/// folding its `..` back in would; one from home and an absolute one too, and none that leads
/// back into the vault.
#[test]
fn a_link_out_of_the_vault_names_its_absolute_path() {
    let link = |kind, target: &str| markdown::Link {
        range: 0..0,
        kind,
        target: target.to_string(),
        anchor: None,
        alias: None,
    };
    let (root, home) = (Path::new("/v"), Some(Path::new("/home/me")));
    let out = |rel, kind, target| {
        outside_path(root, home, rel, &link(kind, target)).map(|p| p.display().to_string())
    };
    assert_eq!(
        out("notes/a.md", LinkKind::Markdown, "../../proj/x.md").as_deref(),
        Some("/proj/x.md")
    );
    assert_eq!(out("a.md", LinkKind::Markdown, "../v/b.md"), None);
    assert_eq!(out("a.md", LinkKind::Markdown, "b.md"), None);
    assert_eq!(
        out("a.md", LinkKind::Wiki, "~/proj").as_deref(),
        Some("/home/me/proj")
    );
    assert_eq!(
        out("a.md", LinkKind::Wiki, "/srv/data").as_deref(),
        Some("/srv/data")
    );
    assert_eq!(out("a.md", LinkKind::Wiki, "Note"), None);
    assert_eq!(out("a.md", LinkKind::External, "/x"), None);
}

/// Go to Definition on a link to a folder outside the vault answers its path with a `/` after
/// it, which the window shows in the Files pane; the vault's own file still wins a wikilink.
#[test]
fn a_link_to_a_folder_outside_the_vault_is_followed() {
    let vault = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let dir = outside.path().canonicalize().unwrap();
    let dir = dir.to_str().unwrap();
    let note = format!("[x]({dir}) and [[{dir}]]\n");
    std::fs::write(vault.path().join("a.md"), &note).unwrap();
    let cache = tempfile::tempdir().unwrap();
    let db = cache.path().join("i.db");
    Index::open(&db)
        .unwrap()
        .reconcile(vault.path(), |_| {})
        .unwrap();
    let notes = Notes::open_at(
        vault.path().to_path_buf(),
        &db,
        std::sync::mpsc::channel().0,
        Arc::new(Ignored::new(vault.path().to_path_buf())),
        Arc::default(),
    )
    .unwrap();
    let at = |character| Pos { line: 0, character };
    let found = notes.definition("a.md", at(1)).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].path, format!("{dir}/"));
    assert!(!found[0].missing);
    let wiki = note.find("[[").unwrap() as u32 + 3;
    assert_eq!(
        notes.definition("a.md", at(wiki)).unwrap()[0].path,
        format!("{dir}/")
    );
    // Nor is it a link to a note nobody wrote.
    assert!(notes.diagnose("a.md", &note).unwrap().is_empty());
}

/// A link to a folder of the vault answers the folder, which the Files pane reveals, and never
/// the note New File would write for it.
#[test]
fn a_link_to_a_folder_of_the_vault_is_followed() {
    let vault = tempfile::tempdir().unwrap();
    std::fs::create_dir(vault.path().join("sub")).unwrap();
    std::fs::write(vault.path().join("a.md"), "[[sub]] [x](sub/)\n").unwrap();
    let cache = tempfile::tempdir().unwrap();
    let db = cache.path().join("i.db");
    Index::open(&db)
        .unwrap()
        .reconcile(vault.path(), |_| {})
        .unwrap();
    let root = vault.path().canonicalize().unwrap();
    let notes = Notes::open_at(
        root.clone(),
        &db,
        std::sync::mpsc::channel().0,
        Arc::new(Ignored::new(root.clone())),
        Arc::default(),
    )
    .unwrap();
    let sub = format!("{}/", root.join("sub").display());
    for character in [3, 10] {
        let found = notes
            .definition("a.md", Pos { line: 0, character })
            .unwrap();
        assert_eq!(
            (found[0].path.as_str(), found[0].missing),
            (sub.as_str(), false)
        );
    }
}

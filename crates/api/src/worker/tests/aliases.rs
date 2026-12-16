//! A file's second paths, a link to it or a hard link, which the index keeps as aliases of its
//! row, and links to nothing waiting for their file.

use super::*;

/// A link to nothing, one the walk found or one made since, is listed as the second path to its
/// file once that appears, and its folder listed again, though the watcher hears of the file in
/// the file's folder alone; and one whose file goes is one again, and listed so once more when it
/// comes back. Depends on real inotify events.
#[test]
fn a_link_to_nothing_is_listed_with_its_file_once_that_appears() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("real")).unwrap();
    std::os::unix::fs::symlink("real/a.md", root.path().join("a.md")).unwrap();
    let f = Fixture::open_dir(root, VaultConfig::default());
    let root = f.vault.root().to_path_buf();
    let aliased = |rel: &str| {
        let listed = f.vault.list_dir("").unwrap();
        listed.iter().any(|r| r.rel_path == rel && r.alias)
    };
    let root_listed =
        |e: &Event| matches!(e, Event::DirsChanged(dirs) if dirs.iter().any(String::is_empty));
    std::os::unix::fs::symlink("real/b.md", root.join("b.md")).unwrap();
    assert!(f.wait(root_listed).is_some(), "the new link went unheard");

    f.write("real/a.md", "a\n");
    f.write("real/b.md", "b\n");
    assert!(
        f.wait(root_listed).is_some(),
        "the links' folder was not listed again"
    );
    assert!(
        poll_until(|| aliased("a.md") && aliased("b.md"), BUDGET),
        "a link was not listed with its file"
    );
    assert_eq!(
        f.vault.file_paths(false).unwrap(),
        ["real/a.md", "real/b.md"]
    );

    std::fs::remove_file(root.join("real/a.md")).unwrap();
    assert!(
        f.wait(|e| matches!(e, Event::FileRemoved(p) if p == "a.md"))
            .is_some(),
        "the link outlived its file"
    );
    f.write("real/a.md", "again\n");
    assert!(
        poll_until(|| aliased("a.md"), BUDGET),
        "the file came back unheard"
    );
}

/// A link to nothing the walk finds in a folder linked in from outside the vault is listed with
/// its file once that appears, as one in the vault is, and a walk of the folder keeps it so.
/// Depends on real inotify events.
#[test]
fn a_link_to_nothing_in_a_linked_folder_is_listed_once_its_file_appears() {
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink("gone.md", outside.path().join("dead.md")).unwrap();
    let root = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), root.path().join("linked")).unwrap();
    let f = Fixture::open_dir(root, VaultConfig::default());
    std::fs::write(outside.path().join("gone.md"), "here\n").unwrap();
    let listed = || {
        let listed = f.vault.list_dir("linked").unwrap();
        listed
            .iter()
            .any(|r| r.rel_path == "linked/dead.md" && r.alias)
    };
    assert!(
        poll_until(listed, BUDGET),
        "the link was not listed with its file"
    );
    // A linked folder is walked with the vault (`Index::reconcile_with`), and the walk waited for
    // is this one, the events before it drained.
    while f.events.try_recv().is_ok() {}
    f.vault.rescan_dir("linked").unwrap();
    assert!(f.wait(|e| matches!(e, Event::Reconciled(_))).is_some());
    assert!(listed(), "the walk made the link the row");
    assert_eq!(f.vault.file_paths(false).unwrap(), ["linked/gone.md"]);
}

/// A link and the file beside it made at once in a linked folder, the link first, are listed as
/// the walk lists them: the file as the row and the link as its second path, whichever of the two
/// the batch takes in first. Depends on real inotify events.
#[test]
fn a_link_made_with_its_file_in_a_linked_folder_is_its_alias() {
    let outside = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), root.path().join("linked")).unwrap();
    let f = Fixture::open_dir(root, VaultConfig::default());
    std::os::unix::fs::symlink("gone.md", outside.path().join("dead.md")).unwrap();
    std::fs::write(outside.path().join("gone.md"), "here\n").unwrap();
    assert!(
        poll_until(|| f.vault.file_paths(false).unwrap().len() == 1, BUDGET),
        "the file went unheard"
    );
    assert_eq!(f.vault.file_paths(false).unwrap(), ["linked/gone.md"]);
}

/// Both paths to a file a link into the vault names are listed, the link as the second one, and
/// the index keeps one row, under the file's own path however deep, as a Reload of either folder
/// keeps it.
#[test]
fn a_link_into_the_vault_is_listed_beside_its_file_under_one_row() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("real")).unwrap();
    std::fs::write(root.path().join("real/pre.md"), "pre\n").unwrap();
    std::os::unix::fs::symlink("real/pre.md", root.path().join("pre.md")).unwrap();
    let f = Fixture::open_dir(root, VaultConfig::default());
    // A listing's files as `(path, a row of the index, a second path)`.
    let files = |dir: &str| -> Vec<(String, bool, bool)> {
        (f.vault.list_dir(dir).unwrap().into_iter())
            .filter(|r| r.kind != accent_core::walk::FileKind::Dir)
            .map(|r| (r.rel_path, r.id != 0, r.alias))
            .collect()
    };
    for dir in ["real", ""] {
        assert_eq!(files(""), [("pre.md".to_string(), false, true)]);
        assert_eq!(files("real"), [("real/pre.md".to_string(), true, false)]);
        assert_eq!(f.vault.file_paths(false).unwrap(), ["real/pre.md"]);
        f.vault.rescan_dir(dir).unwrap();
        assert!(
            f.wait(|e| matches!(e, Event::Reconciled(s) if s.dir == dir))
                .is_some()
        );
    }
    assert_eq!(files(""), [("pre.md".to_string(), false, true)]);
    assert_eq!(f.vault.file_paths(false).unwrap(), ["real/pre.md"]);
    // Go to File finds the file by the second path's name too.
    assert_eq!(
        f.vault.note_aliases().unwrap(),
        [("pre.md".to_string(), "real/pre.md".to_string())]
    );
}

/// A folder renamed keeps its files' rows, a hard link outside it staying the second path to the
/// file it holds, as the walk ranks them (the shallowest, then the first by name).
#[test]
fn a_folder_renamed_keeps_its_files_rows_over_a_hard_link_outside() {
    let root = tempfile::tempdir().unwrap();
    for dir in ["f", "z"] {
        std::fs::create_dir(root.path().join(dir)).unwrap();
    }
    std::fs::write(root.path().join("f/a.md"), "a\n").unwrap();
    std::fs::hard_link(root.path().join("f/a.md"), root.path().join("z/h.md")).unwrap();
    let f = Fixture::open_dir(root, VaultConfig::default());
    // The rows, and the second paths as Go to File finds files by them.
    let held = |row: &str, alias: &str| {
        assert_eq!(f.vault.file_paths(false).unwrap(), [row]);
        let pair = (alias.to_string(), row.to_string());
        assert_eq!(f.vault.note_aliases().unwrap(), [pair]);
    };
    held("f/a.md", "z/h.md");

    let moves = [("f".to_string(), "g".to_string())];
    f.vault
        .rename(&f.vault.plan_moves(&moves).unwrap(), true)
        .unwrap();
    f.vault.settle_index();
    held("g/a.md", "z/h.md");
}

/// A link written to a second path's name follows that path, not the file's: the file renamed
/// leaves it as written, leading on through a hard link and nowhere through a link into the
/// vault, which the rename leaves leading nowhere, and the second path renamed takes it along.
#[test]
fn a_link_written_to_an_alias_follows_the_alias() {
    let root = tempfile::tempdir().unwrap();
    for dir in ["real", "z"] {
        std::fs::create_dir(root.path().join(dir)).unwrap();
    }
    let path = |rel: &str| root.path().join(rel);
    std::fs::write(path("real/pre.md"), "pre\n").unwrap();
    std::os::unix::fs::symlink("real/pre.md", path("short.md")).unwrap();
    std::fs::hard_link(path("real/pre.md"), path("z/hard.md")).unwrap();
    std::fs::write(path("d.md"), "[[short]] [[hard]] [[pre]]\n").unwrap();
    let f = Fixture::open_dir(root, VaultConfig::default());
    let rename = |from: &str, to: &str| {
        let moves = [(from.to_string(), to.to_string())];
        f.vault
            .rename(&f.vault.plan_moves(&moves).unwrap(), true)
            .unwrap();
        f.vault.settle_index();
    };
    let text = || std::fs::read_to_string(f.root.path().join("d.md")).unwrap();
    let leads = |name: &str| f.vault.resolve_link(name).unwrap();
    assert_eq!(leads("short").as_deref(), Some("real/pre.md"));
    assert_eq!(leads("hard").as_deref(), Some("real/pre.md"));

    rename("real/pre.md", "real/post.md");
    assert_eq!(text(), "[[short]] [[hard]] [[post]]\n");
    assert_eq!(leads("hard").as_deref(), Some("real/post.md"));
    assert_eq!(leads("short"), None);

    rename("z/hard.md", "z/firm.md");
    assert_eq!(text(), "[[short]] [[firm]] [[post]]\n");
    assert_eq!(leads("firm").as_deref(), Some("real/post.md"));
}

/// News of a second path to a file makes it the alias of the file's row, never a row of its own,
/// whichever comes first: a link heard of before the file it names, and a hard link made while
/// open, which keeps the file under a row of its own once the row's path goes. A move heard as
/// its new name and then its old one stays a row, and so does a real file written over a link.
/// The hand-overs are the test's own, so the order is too.
#[test]
fn news_of_a_second_path_makes_it_an_alias() {
    let root = tempfile::tempdir().unwrap();
    let root_path = root.path().canonicalize().unwrap();
    std::fs::create_dir(root_path.join("t")).unwrap();
    std::fs::write(root_path.join("t/x.md"), "x\n").unwrap();
    let cache = tempfile::tempdir().unwrap();
    let db = cache.path().join("index.db");
    let (tx, rx) = channel();
    let (events, event_rx) = channel();
    let worker = spawn(
        root_path.clone(),
        Index::open(&db).unwrap(),
        rx,
        tx.clone(),
        events,
        false,
        Arc::new(AtomicU8::new(RUN)),
        Arc::new(Ignored::new(PathBuf::new())),
        None,
    )
    .unwrap();
    assert!(wait_for(&event_rx, |e| matches!(e, Event::Reconciled(_)), BUDGET).is_some());
    let path = |rel: &str| root_path.join(rel);
    // Hand `news` over at once and say the rows and the aliases, `(row, alias)`, once it is in.
    let after = |news: Vec<VaultEvent>| {
        tx.send(Msg::Watched(news)).unwrap();
        let (reply, settled) = channel();
        tx.send(Msg::Settled(reply)).unwrap();
        settled.recv_timeout(BUDGET).unwrap();
        let ix = Index::open(&db).unwrap();
        let mut rows = ix.file_paths(false).unwrap();
        rows.sort();
        (rows, ix.aliases().unwrap())
    };
    let pair = |row: &str, alias: &str| (row.to_string(), alias.to_string());

    std::fs::write(path("t/y.md"), "y\n").unwrap();
    std::os::unix::fs::symlink("t/y.md", path("y.md")).unwrap();
    let news = vec![
        VaultEvent::Changed(path("y.md")),
        VaultEvent::Changed(path("t/y.md")),
    ];
    assert_eq!(
        after(news),
        (
            vec!["t/x.md".into(), "t/y.md".into()],
            vec![pair("t/y.md", "y.md")]
        )
    );

    std::fs::rename(path("t/x.md"), path("t/z.md")).unwrap();
    let news = vec![
        VaultEvent::Changed(path("t/z.md")),
        VaultEvent::Removed(path("t/x.md")),
    ];
    assert_eq!(after(news).0, ["t/y.md", "t/z.md"], "a move");

    std::fs::hard_link(path("t/z.md"), path("h.md")).unwrap();
    let news = vec![VaultEvent::Changed(path("h.md"))];
    assert_eq!(
        after(news).1,
        [pair("t/z.md", "h.md"), pair("t/y.md", "y.md")]
    );
    std::fs::remove_file(path("t/z.md")).unwrap();
    let news = vec![VaultEvent::Removed(path("t/z.md"))];
    assert_eq!(
        after(news),
        (
            vec!["h.md".into(), "t/y.md".into()],
            vec![pair("t/y.md", "y.md")]
        )
    );

    std::fs::remove_file(path("y.md")).unwrap();
    std::fs::write(path("y.md"), "mine\n").unwrap();
    let news = vec![VaultEvent::Changed(path("y.md"))];
    assert_eq!(
        after(news),
        (vec!["h.md".into(), "t/y.md".into(), "y.md".into()], vec![])
    );
    tx.send(Msg::Shutdown).unwrap();
    worker.join().unwrap();
}

/// A link to a file the vault reaches through a folder linked in somewhere other than above the
/// link is that file's second path, as the walk keeps it, though the batch names the link first.
#[test]
fn news_of_a_link_into_a_folder_linked_elsewhere_makes_it_an_alias() {
    let outside = tempfile::tempdir().unwrap();
    let outside_path = outside.path().canonicalize().unwrap();
    let root = tempfile::tempdir().unwrap();
    let root_path = root.path().canonicalize().unwrap();
    std::fs::create_dir(root_path.join("notes")).unwrap();
    std::os::unix::fs::symlink(&outside_path, root_path.join("linked")).unwrap();
    let cache = tempfile::tempdir().unwrap();
    let db = cache.path().join("index.db");
    let (tx, rx) = channel();
    let (events, event_rx) = channel();
    let worker = spawn(
        root_path.clone(),
        Index::open(&db).unwrap(),
        rx,
        tx.clone(),
        events,
        false,
        Arc::new(AtomicU8::new(RUN)),
        Arc::new(Ignored::new(PathBuf::new())),
        None,
    )
    .unwrap();
    assert!(wait_for(&event_rx, |e| matches!(e, Event::Reconciled(_)), BUDGET).is_some());

    std::fs::write(outside_path.join("y.md"), "y\n").unwrap();
    std::os::unix::fs::symlink(outside_path.join("y.md"), root_path.join("notes/x.md")).unwrap();
    tx.send(Msg::Watched(vec![
        VaultEvent::Changed(root_path.join("notes/x.md")),
        VaultEvent::Changed(root_path.join("linked/y.md")),
    ]))
    .unwrap();
    let (reply, settled) = channel();
    tx.send(Msg::Settled(reply)).unwrap();
    settled.recv_timeout(BUDGET).unwrap();
    let ix = Index::open(&db).unwrap();
    assert_eq!(ix.file_paths(false).unwrap(), ["linked/y.md"]);
    assert_eq!(
        ix.aliases().unwrap(),
        [("linked/y.md".to_string(), "notes/x.md".to_string())]
    );
    tx.send(Msg::Shutdown).unwrap();
    worker.join().unwrap();
}

/// Renaming or deleting either path through the vault does to that path what a file manager
/// does: a link renamed is still the second path to its file, one deleted leaves the file, and
/// the file renamed or deleted leaves the link leading nowhere, a link to nothing again.
#[test]
fn renaming_or_deleting_either_path_moves_that_path_alone() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("real")).unwrap();
    std::fs::write(root.path().join("real/pre.md"), "pre\n").unwrap();
    std::os::unix::fs::symlink("real/pre.md", root.path().join("pre.md")).unwrap();
    let f = Fixture::open_dir(root, VaultConfig::default());
    let rename = |from: &str, to: &str| {
        let moves = [(from.to_string(), to.to_string())];
        f.vault
            .rename(&f.vault.plan_moves(&moves).unwrap(), true)
            .unwrap();
        f.vault.settle_index();
    };
    // The root's files as `(path, a second path, a link to nothing)`.
    let root_files = || -> Vec<(String, bool, bool)> {
        (f.vault.list_dir("").unwrap().into_iter())
            .filter(|r| r.kind != accent_core::walk::FileKind::Dir)
            .map(|r| (r.rel_path, r.alias, r.dangling))
            .collect()
    };
    let rows = || f.vault.file_paths(false).unwrap();

    rename("pre.md", "short.md");
    assert!(
        f.root.path().join("short.md").is_symlink(),
        "the link itself moved"
    );
    assert_eq!(root_files(), [("short.md".to_string(), true, false)]);
    assert_eq!(rows(), ["real/pre.md"]);

    f.vault.delete("short.md").unwrap();
    f.vault.settle_index();
    assert_eq!(root_files(), []);
    assert_eq!(rows(), ["real/pre.md"], "the file stayed");

    std::os::unix::fs::symlink("real/pre.md", f.root.path().join("pre.md")).unwrap();
    rename("real/pre.md", "real/moved.md");
    assert_eq!(root_files(), [("pre.md".to_string(), false, true)]);
    assert_eq!(rows(), ["real/moved.md"]);
}

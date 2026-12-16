//! Headless `ACCENT_BENCH_*` drills under Xvfb, printing timings or state before quitting.
//! [`install_bench_hooks`] catalogs entry points; area modules share helpers here.

use super::*;

mod animation;
mod answer;
mod attach;
mod blocks;
mod chrome;
mod coast;
mod compare;
mod complete;
mod corpus;
mod dangling;
mod debug;
mod diagnostics;
mod diagram;
mod diagram_nav;
mod dismiss;
mod export;
mod files;
mod find;
mod folders;
mod git;
mod goals;
mod goto;
mod graph;
mod ignored;
mod image;
mod info;
mod kernel;
mod keys;
mod keys_typing;
mod keys_xtest;
mod links;
mod listed;
mod loading;
mod loose;
mod memory;
mod menus;
mod minimap;
mod motion;
mod native;
mod notebook;
mod notebook_debug;
mod notebook_lsp;
mod notebook_paper;
mod opens;
mod outline;
mod outside;
mod panes;
mod paper;
mod paste;
mod pdf;
mod pdf_draw;
mod pdf_form;
mod pdf_hover;
mod pdf_loupe;
mod pdf_outline;
mod pdf_picture;
mod pdf_remote;
mod pdf_reread;
mod pdf_scroll;
mod pdf_select;
mod pdf_text;
mod pdf_turned;
mod pdf_windows;
mod pdf_words;
mod pdf_zoom;
mod present;
mod preview;
mod quickfix;
mod recent;
mod refer;
mod replace;
mod retype;
mod scroll;
mod search;
mod shells;
mod shots;
mod sort;
mod start;
mod sticky;
mod style;
mod suggest;
mod surfaces;
mod symbols;
mod synctex;
mod tags;
mod tasks;
mod terminal_editor;
mod toasts;
mod toggle;
mod typed;
mod user_commands;
mod wheel;

pub(crate) use answer::{OFFLINE_WRITE, REFUSED_WRITE, SLOW_RELOAD_MS, SLOW_WRITE_MS, hold};
use answer::{bench_answer, bench_answer_doc, bench_answer_same};
use attach::bench_attach;
use chrome::{bench_chrome, bench_chrome_find, bench_chrome_keys};
use compare::{
    bench_compare, bench_compare_clicks, bench_compare_conflict, bench_compare_diag,
    bench_compare_drawing, bench_compare_folds, bench_compare_gap, bench_compare_gutter,
    bench_compare_large, bench_compare_left, bench_compare_lines, bench_compare_merge,
    bench_compare_pads, bench_compare_page, bench_compare_pick, bench_compare_press,
    bench_compare_reader, bench_compare_released, bench_compare_row, bench_compare_runaway,
    bench_compare_session, bench_compare_stale, bench_compare_typing, bench_compare_unfold,
};
use diagnostics::bench_diagnostics;
use diagram::bench_diagram;
use export::bench_export;
use files::{
    bench_carry, bench_clip, bench_clip_outside, bench_clip_stop, bench_close,
    bench_download_folder, bench_hidden, bench_paths, bench_save_as, bench_templates,
    bench_transfer,
};
use find::bench_find;
use folders::{
    bench_drag_out, bench_drop, bench_expand, bench_menu, bench_menu_press, bench_move,
    bench_unfold, bench_watch,
};
use git::{
    bench_git, bench_git_branch, bench_git_close, bench_git_commit_focus, bench_git_focus,
    bench_git_init, bench_git_log_failed, bench_git_markers, bench_git_press, bench_git_rebase,
    bench_git_refresh, bench_git_scroll, bench_git_switch, bench_git_sync_all,
    bench_git_sync_over_fetch,
};
use goals::bench_goals;
use image::{bench_image, bench_image_look, bench_preview_look};
use info::bench_info;
use keys::bench_keys;
use keys_typing::bench_list;
use keys_xtest::{bench_box_drag, bench_menu_caret, bench_occurrence_keys};
use links::bench_links;
pub(crate) use loading::SLOW_READ_MS;

/// Whether the next comparison a Git row asks for fails to read, as one over a dropped link
/// does: `ACCENT_BENCH_FAIL_GIT_READ`.
pub(crate) static FAIL_GIT_READ: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Whether the Git pane's next `git log` fails, as one over a dropped link does:
/// `ACCENT_BENCH_FAIL_GIT_LOG`.
pub(crate) static FAIL_GIT_LOG: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// How long each of the Git pane's calls holds on its worker, as one round trip to a distant
/// host would: `ACCENT_BENCH_SLOW_GIT`.
pub(crate) static SLOW_GIT_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
use minimap::bench_minimap;
use notebook::bench_notebook;
use outline::bench_outline;
use panes::{
    bench_apart, bench_back, bench_collapse, bench_cycle, bench_layout, bench_layout_pick,
    bench_panes, bench_pin, bench_pin_window, bench_pins_restored, bench_reload, bench_tabs,
    bench_tree,
};
use pdf::{
    bench_pdf, bench_pdf_broken, bench_pdf_deep, bench_pdf_insert, bench_pdf_pages,
    bench_pdf_render, bench_pdf_strip,
};
pub(crate) use pdf_draw::heard;
use pdf_draw::{bench_drawing, bench_sketch};
use pdf_outline::{bench_pdf_bookmarks, bench_pdf_comments};
use pdf_remote::{
    bench_pdf_closed, bench_pdf_deleted, bench_pdf_dropped, bench_pdf_failed, bench_pdf_renaming,
    bench_pdf_stale,
};
use replace::bench_replace;
use scroll::bench_scroll;
use search::bench_search;
use shells::{bench_hold, bench_shell_keys, bench_term};
pub(crate) use start::bench_start;
use style::{
    bench_drag_fold, bench_follow, bench_listing, bench_numbers, bench_occurrences, bench_reveal,
    bench_seam, bench_style, bench_theme, bench_typing, bench_wrap,
};
use tags::bench_tags;
use user_commands::bench_commands;

/// Install opt-in headless drills that print timings or state, then quit.
/// Use a generated scratch vault and isolated state; drills may write files,
/// config or repositories. `STYLE`, `OCCUR`, `SUGGEST` typing modes, `MEMORY`,
/// `MOVE` and `SCROLL` require a vault under `/tmp` (`scratch_only`).
/// Repository-writing drills also require the vault to be its repository root
/// (`own_repository_only`), preventing writes to an enclosing checkout's index.
/// Run under Xvfb; `build-aux/xtest.py :N "<steps>"` supplies real input for
/// interactive modes. `RUST_LOG=accent=debug` adds query timing breakdowns.
/// Detailed cases live in each area's bench module. Values below follow the
/// named variable's `=`; paths are vault-relative unless stated otherwise.
///
/// - `ACCENT_BENCH_EXPAND=<rel_path>`: directory-expansion timing.
/// - `ACCENT_BENCH_SWITCHER=<query>`: palette timing and initial rows; `1`
///   only opens it. Modes: `dismiss:<relA>,<relB>` (XTEST outside clicks),
///   `prefs` (Preferences timing), `ignored:<rel>` (ignored-note opening),
///   `early:<query>` (corpus arrival), `symbol:<query>` (Go to Symbol),
///   `goto:<relA>,<relB>` (Go to File's keyboard, XTEST, then its size against Open Recent's
///   and the `Ctrl+Tab` card's), `recent:<vault>,<rel>` (Open Recent's Shift+Return and
///   Shift+click, XTEST, `recent::bench_recent`), `opening:<rounds>,<recents>[,<rel>…]` (Open
///   Recent from `Ctrl+R` to its first frame and through its opening, XTEST,
///   `recent::bench_opening`), `forget` (Delete on an Open Recent row, XTEST,
///   `recent::bench_forget`), `typed:<action>[,<recents>];<query>;…` (the frames a typed query's
///   rows cost, `typed::bench_typed`).
/// - `ACCENT_BENCH_GIT=1`: Git pane rows, controls and refreshes. Modes:
///   `press:<path>` (hold for XTEST), `init` (discover a new repository),
///   `init:command` (Initialize Git Repository, local or remote),
///   `close:<pull|push|fetch>` (close during work), `sync` (sync during fetch),
///   `focus` (row keyboard focus), `scroll` (stable scrolled rows), `commit`
///   (post-commit focus), `switch` (repository-switch races), `markers:<rel>`
///   (conflict resolution), `branch` (branch popover, branch-name validation),
///   `syncall`, `refresh:<rel>,<other>` (each refresh's timing and what the pane shows while it
///   is on its way), `log_failed` (a history whose first read fails, and its Retry).
/// - `ACCENT_BENCH_START=1`: start screen on a `--new-window` launch,
///   handled by `start::bench_start` without an `App`.
/// - `ACCENT_BENCH_KEYS=1`: editor key semantics and completion acceptance.
///   `<rel_note>` checks Return/Tab on list lines; `occur:<rel>` checks
///   occurrence shortcuts; `box:<rel>` checks Shift+Alt pointer selections;
///   `surfaces:<code>,<note>,<ipynb>` asks the same keys of every editor surface
///   (`surfaces::bench_surfaces`), in a scratch vault under `/tmp`.
/// - `ACCENT_BENCH_SUGGEST=escape:<rel>`: Escape with popup/ghost/find/compare
///   layers; `ghost:<rel>`: ghost-session progress and preference lifecycle;
///   `words:<rel>`: word-suggestion toggles and XTEST popup activation.
///   Typing modes require a scratch vault under `/tmp`.
/// - `ACCENT_BENCH_COMPLETE=note:<rel>`: note link/tag completion;
///   `code:<rel>`: member completion with an installed language server.
/// - `ACCENT_BENCH_CHROME=1`: focus fades. Modes: `<relA>,<relB>` (split-pane
///   fades/timing), `keys:<note>,<pdf>` (navigation), `find:<a>,<b>,<c>`
///   (active-pane/find focus), `present:<note>,<pdf>,<image>,<side>`
///   (presentation and restored layout), `laser` (presentation's laser
///   pointer, XTEST; writes into a scratch vault), `paging` (the keys turning a presented
///   diagram's and PDF's pages, the page the status bar names and a presented PDF page alone and
///   centred, XTEST; writes into a scratch vault), `toasts` (toast replacement/counts).
/// - `ACCENT_BENCH_PATHS=1`: path-entry completion and sizing.
/// - `ACCENT_BENCH_STYLE=<rel_path>`: styling latency, tag transfer and edits.
///   Modes: `typing:<rel>` (4–256 KB typing), `wrap:<rel>,<rel>…` (wrap indent,
///   including 10k code lines in the last file), `dragfold:<rel>` (XTEST folded
///   selection drag), `seam:<rel>` (hidden-line layout), `listing:<rel>`
///   (LaTeX listing colours), `blocks:<rel>` (a long note's blocks of code coloured after it
///   opens, an edit, Undo and an edit while they are highlighted, `blocks::bench_blocks`).
///   Every mode requires a scratch vault under `/tmp`.
/// - `ACCENT_BENCH_PANES=<relA>,<relB>`: tab moves, a reveal across panes and divider
///   stepping; `shells:<rel>`: two shells in split panes ending, one with the keyboard;
///   `bar:<a>,<b>,<c>`: a closed pane's keyboard, on its find bar or in its last tab;
///   `chords:<rel>`: the editing chords in the note, the tree and the find bar (XTEST);
///   `click:<first>,<rel>,…`: each `rel` split off beside `first` and clicked into, which has
///   to activate its pane with the keyboard; a ring inside its pane (XTEST; `shell`, `diff`).
/// - `ACCENT_BENCH_COMPARE=<rel_path>`: disk comparison alignment/focus.
///   Modes: `pads:<rel_path>` (paragraph padding), `lines:<rel_path>`
///   (line staging), `row:<repo_rel>`, `row:stale:<repo_rel>`,
///   `row:staged:<repo_rel>`, `row:commit:<repo_rel>` (Changes/Staged/history
///   rows, a history file shown alone by Show Changes), `pick:<repo_rel>`
///   (repository-pick race), `clicks` (row activation), `released` (a view let go of while
///   still a window's focus),
///   `stale:<rel>` (buffer/disk mismatch), `diag:<rel_text_file>` (hidden
///   diagnostics), `gutter:<rel_text_file>` (hold for screenshot),
///   `conflict:<rel_text_file>` (sync banner), `left:<rel>` (leave comparison),
///   `folds:<rel>` (fold/run overlap), `gap:<rel>` (expand runs), `page:<rel>`
///   (zoom/indent), `press:<rel>` (XTEST hunk actions), `reader:<rel>` (reader
///   input before first hunk), `merge:<rel>` (XTEST conflict actions),
///   `unfold:<rel>` (unchanged lines/divider), `runaway:<rel>` (repeated padding),
///   `typing:<rel>` or `typing:short:<rel>` (XTEST edits; short is under 16 KB),
///   `session:save:<rel>,<other>` then `session:back:…` (restart restoration
///   using one scratch home), `large:<rel>` (main-loop timing), `drawing:<repo_rel>` and
///   `drawing:worktree:<repo_rel>` (a diagram's drawing, its changes stepped through and
///   flipped, Show Changes and Show Drawing), `drawing:kept:<rel>,…` then `drawing:back:<rel>,…`
///   (working-tree comparisons kept, then restored by the next launch), `drawing:retry:<rel>`
///   (its first read failing, under `ACCENT_BENCH_FAIL_GIT_READ`).
/// - `ACCENT_BENCH_MEMORY=<note>,<code>,<pdf>[,<rounds>]`: object/process and
///   resident-memory retention across closes. Requires `/tmp` scratch vault.
/// - `ACCENT_BENCH_IMAGE=<rel_png>,<rel_other_png>`: zoom and replaced-image
///   reload; `zoom:<rel_svg>,…`: SVG zoom sources; `copy:<rel>,…`: the image's menu and Copy
///   Image.
/// - `ACCENT_BENCH_IMAGE_LOOK=<rel>,<rel>,…`: image classification/recolouring
///   across themes and inversion.
/// - `ACCENT_BENCH_PREVIEW_LOOK=<rel_note>`: preview image themes and requests; `copy:<rel_note>`:
///   each picture's menu and Copy Image.
/// - `ACCENT_BENCH_ANIMATION=1`: an animated GIF playing in the preview and its tab, and its
///   timer stopped where hidden (`animation::bench_animation`).
/// - `ACCENT_BENCH_PREVIEW=render`: the preview's page of a note it writes, against `preview.expected`; `saved`: a saved search's rows as the vault changes and a link to a search's results followed into the Search pane (a scratch vault); `tasks`: each kind of task box clicked through XTEST, beside its note, alone and presented (a scratch vault, `tasks::run`); `time:<rel>`: its render, patch and scroll
///   costs (`native::bench_preview`).
/// - `ACCENT_BENCH_COAST=1`: a zoom while the scrolled window coasts from a fling, in a diagram,
///   an image, a notebook, a note and its preview, by pinch, Ctrl+wheel and chord
///   (`coast::bench_coast`). Writes `coast.*` into a scratch vault.
/// - `ACCENT_BENCH_STICKY=1`: a note's caret line kept out from under its sticky heading after
///   keys typed through XTEST (`sticky::bench_sticky`). Writes `Sticky.md` into a scratch vault.
/// - `ACCENT_BENCH_TERM=1`: shell titles and saved terminal sessions.
/// - `ACCENT_BENCH_LINKS=1`: a shell's file links lit and opened through XTEST, under a scratch
///   HOME (`links::bench_links`).
///   `--terminal` uses a vault-less window; a vault launch opens a shell tab.
///   Use scratch `TMPDIR` so it cannot join the user's running holder.
/// - `ACCENT_BENCH_SHELL_KEYS=1`: `Ctrl+S` in a shell without window focus.
/// - `ACCENT_BENCH_HOLD=open` then `back`: shell persistence and close, using
///   one scratch state, and with Restore Terminal Output the output kept across a holder ended
///   by SIGTERM in between; `early`: shells closed before startup; `behind` then
///   `named`: a restored shell's tab behind another titled before it is shown.
/// - `ACCENT_BENCH_COMMANDS=run`: the user's commands from Run Command and their shortcuts, through
///   XTEST; `open` then `back`: on one scratch state, only a command still running comes back;
///   `prefs`: Preferences → Commands. Its shells are real: a scratch `HOME`, as for `HOLD`.
/// - `ACCENT_BENCH_EDITOR=prefs`: Preferences → Text Editor lists the editors the login shell
///   finds; `open`: files opened, ended and replaced in a terminal editor's tabs; `keys`: the
///   chords a terminal editor keeps, through XTEST; `accent`: Open in Accent's Editor and when
///   closing asks; `hold` then `back`: its tab put back with its editor; `line`: search hits and
///   Go to Symbol at their line, and a custom command's; `panes`: a note's preview tab, Outline
///   and References following a save. Its editors are
///   `build-aux/fake-editor.sh` alone, in a scratch `HOME` (`terminal_editor::bench_editor`).
/// - `ACCENT_BENCH_PDF=<rel_path>`: fit, save, rename and external reload.
///   Writes and moves the file; use a scratch multipage PDF. Modes:
///   `stale:<rel_path>` (remote conflicts), `failed:<rel_path>` (read-only
///   host/retry), `dropped:<rel_path>` (disconnect/reconnect and note relinking),
///   `renaming:<rel_path>` (rename during upload; remote PDF of several MB),
///   `closed:<rel_path>` (close during save; remote: while refused, then while
///   the link is down), `deleted:<rel_path>,<replacement>` (remote: deleted on
///   the host with a refused page, then replaced), `pages:<rel_path>` (page edits,
///   undo/redo and note links; generated `Attachments/pages.pdf`),
///   `insert:<rel_path>,<source>` (drop insertion; put scratch copies of
///   generated `Attachments/pages.pdf` and `Attachments/comments.pdf` at root),
///   `strip:<rel_path>` (40 s XTEST hover/drag),
///   `bookmarks:<rel_path>[,<rel_diagram>]` (what the Outline pane holds, outline following),
///   `render:<rel_path>` (tiles/thumbnail bursts; hundreds of heavy pages),
///   `zoom:<rel_path>[,<shot_directory>]` (immediate zoom quality and time to sharp tiles),
///   `pinch:<rel_path>` (a pinch after an Outline row's jump, after a scroll, and while the
///   scrolled window coasts back off the top from an XTEST wheel, keeps the page under the
///   fingers; generated `Attachments/pages.pdf`),
///   `loupe` (a finger's selection drag, from where its long press hands it over, along a line,
///   on a heading at the view's top and at its left edge, a pen's and a mouse's, and a real mouse
///   drag through XTEST, each with the loupe's place, what it enlarges and how long its band took,
///   held two seconds for a screenshot at `bench loupe hold`; the selection's handles dragged out
///   and back by a finger and by an XTEST mouse; an XTEST mouse's drag held at the view's bottom
///   edge, which scrolls the selection on to the second page; lines over a 30,000-point plot and
///   a drag down them a step a frame; writes and removes `loupe-drill.pdf`),
///   `form` (the fixture form's fields as the tab reads them, the pointer and the tooltip over
///   each, a check box and a radio button clicked, a text field typed into at 100 % and 200 %, a
///   combo box's and a list box's options picked, Tab through every field, Space, Reset Form and
///   its push button, each against the file and undone, through XTEST, the page pictured under
///   `ACCENT_BENCH_SHOTS=<dir>`; writes and removes `form-drill.pdf`),
///   `turned` (on a page turned by `/Rotate` and shown from a box whose corner is not 0 0, its
///   line selected by an XTEST drag, a pen stroke and a text of the Text tool each in the file
///   where the pointer put them and drawn there; writes and removes `turned-drill.pdf`),
///   `words` (through XTEST a double click selecting a word, a drag on from one growing by words,
///   a triple click selecting the line and a fourth press starting over; Ctrl+F taking a word
///   double-clicked as the find bar's query, not two lines nor over a query typed in the bar, and
///   a line over an open bar, and Escape handing the page the keyboard back; Ctrl+Shift+F taking
///   a line to Search; the matches' pixels against the editor's `search-match` colour, light and
///   dark, pictured under `ACCENT_BENCH_SHOTS=<dir>`; then Ctrl+F over a presented note taking the
///   preview's selection, a table cell's, which Ctrl+Shift+F takes too, and a diagram label's being
///   edited; writes and removes `words-drill.pdf`, `words-drill.md` and `words-drill.drawio`),
///   `reread` (a stroke drawn in one tab while the file is open in a window of its own too, as
///   Open in New Window opens it: the frames that tab showed not sharp while it read the file
///   again, which renders changed, and a page it held out of reach drawn afresh after a zoom,
///   and a tab on an alias of the file reading it again; writes and removes `reread-drill.pdf`
///   and `reread-alias.pdf`),
///   `windows` (a note's link to a PDF's page followed by a real Ctrl+click and from the preview
///   while the PDF is open in two windows of its own, with Follow Links into Other Windows on
///   and off: where each lands, every window's page, the active window and GTK's window order;
///   writes and removes `windows-drill.pdf` and `windows-drill.md`),
///   `scroll:<rel_path>` (wheel input and continuous PDF frame pacing, then Alt+wheel paging, `n`
///   at the end and Ctrl+wheel zoom),
///   `broken:<rel_path or absolute path>` (truncation/recovery; scratch file),
///   `deep:<rel_path>[,<percent>]` (800% default; a few text pages),
///   `synctex:<rel_path>[,<word>…]` (source/PDF round trip; scratch LaTeX `-synctex=1`
///   build, or XTEST missing-data menu probe without SyncTeX; with words, Go to Source from
///   each word Find finds and Show in PDF back),
///   `comments:<rel_path>` (tooltips, pinning, highlights and comment outline;
///   scratch generated `Attachments/comments.pdf`),
///   `hover:<rel_path>` (the Ctrl-hover link preview of every link on the first page at 100 %
///   and 200 %, Ctrl held and the pointer moved through XTEST to where each `bench hover aim`
///   line says, each held two seconds for a screenshot; generated `Attachments/comments.pdf`),
///   `walk:<rel_path>` (comment-list loading/cancellation; hundreds of pages),
///   `pen:<rel_path>[,stop][,<n>]` (main-loop gaps under 24 XTEST pen strokes while the PDF text
///   pass runs, or stopped, onto `n` strokes put on the first page first; render-thread work per
///   stroke; the tools' strokes against the file through an erase, its Undo, a move, a turn with
///   its Undo and Redo, and the file broken and mended; writes the file),
///   `ring:<rel_path>` (the ring under the pen's eraser end, told by hand, and its swatches
///   under Light, Dark and Solarized, pictured into `$TMPDIR`),
///   `ring-panes` (a ring in the pane that is not the active one, beside a PDF and beside a
///   diagram, pressed through XTEST: none greyed, and the tool picked on its own tab alone;
///   then every pane's ring out after Reload Window; writes `ring-a.pdf`, `ring-b.pdf` and
///   `ring.drawio`),
///   `text:<rel_path>` (the Text tool through XTEST: a box placed by the mouse with a pen on
///   the seat and sized on the ring before anything is typed, text typed and finished each way,
///   typed again and sized again, moved, erased and emptied, with Undo, against the file,
///   pictured into `$TMPDIR`; writes the file),
///   `select:<rel_path>[,<n>]` (the Select tool through XTEST: a lasso, moves, a wobbling press, a
///   move held at the view's edge carrying its drawing onto the next page, with Ctrl its copies,
///   copy with its PNG and SVG, cut, paste, text pasted as a text of ours and into a Text box,
///   duplicate, delete, the arrows, a corner and a
///   recolour through the ring's Colour and through the palette's Recolour Selection, with Undo, against the file, pictured light and dark into
///   `$TMPDIR`; with `n` strokes, the render thread's time to move and delete them all; then
///   another editor's stroke recoloured, in `select-foreign.pdf` beside it; writes both files),
///   `picture:<rel_path>` (pictures pasted from the clipboard through XTEST, again and undone,
///   stretched, turned, copied and cut; image files and an image dropped as another application
///   drops them, an SVG inserted as its vectors, copied and pasted back, and one as pixels, an
///   image row dragged from the Files tree, an eraser pass; each against the file,
///   a held picture pictured light and dark into `$TMPDIR`; then the render thread's time over a
///   12-megapixel JPEG and the main loop's longest hold as it is copied and pasted back
///   (`copy_hold_ms`, `pasted=`, `paste_hold_ms`); writes the file, and `picture-drill.png` into
///   the vault).
/// - `ACCENT_BENCH_DRAWING=1`: New Drawing; `file`: New File named `Blank.pdf`;
///   `sketch:<rel_note>`: Insert Sketch.
/// - `ACCENT_BENCH_TABS=<rel_note>,<rel_pdf>`: preview/tab close transitions.
///   Modes: `pin:<a>,<b>,<c>,<d>` then `pins` (save/restore one scratch session),
///   `reload:<key>,…` (edits/size after Reload Window; vault, loose file,
///   `--terminal` or `terminal://<name>`), `tree:<a>,<b>,<c>` (XTEST tree
///   clicks/drag; root must list all three), `edited:<pdf>,<diagram>,<note>`
///   (edits keep previews), `pinwin:<a>,<b>,<c>` (move to loose-file window),
///   `apart:<rel>,…` (new-window actions; creates/removes `apart-drill.md`),
///   `cycle:[<w>x<h>:]<a>,<b>,…` (25 s held Ctrl+Tab probe after XTEST `move 700 400; focus`,
///   the last of three or more split off to the right),
///   `back:<a>,<b>[,<ipynb>]` (navigation across edits/reload; with a notebook, which it writes,
///   caret moves far at once, through XTEST, in `a` and between cells), `loose:<rel_pdf>`
///   (loose-file readers/assets; creates/removes `loose-drill/`), `toggle:<a>,<b>`
///   (XTEST `Ctrl+M` between `a` and its preview tab, `toggle::bench_toggle`), `commands`
///   (Run Command's rows over a note and a PDF it writes, `listed::bench_listed`), `opens`
///   (failed opens, other kinds and requests during an open, `opens::bench_opens`),
///   `loading` (tabs up before their files arrive, each kind's, `loading::bench_loading`; writes
///   `loading*` files), `opening:<rel>,…` (on a remote
///   vault, ms until each file's tab is up and its document in, and a text file's save after a
///   line typed, `loading::bench_opening`; writes those files).
///   Remote pin-window/apart modes verify tabs cannot move off the host.
/// - `ACCENT_BENCH_SLOW_READ=<ms>`: delay reads and fetches on workers, as a slow host would, for
///   double-clicks in the `TABS=tree:` drill (`TABS=loading` sets its own).
/// - `ACCENT_BENCH_SLOW_GIT=<ms>`: delay each of the Git pane's calls, as a round trip to a
///   distant host would, for `GIT=refresh:`.
/// - `ACCENT_BENCH_FAIL_GIT_READ=1`: the first comparison a Git row asks for fails to read, for
///   its tab's Retry in the `COMPARE=row:` drill.
/// - `ACCENT_BENCH_FAIL_GIT_LOG=1`: the Git pane's first `git log` fails, for the history's
///   Retry in the `GIT=log_failed` drill.
/// - `ACCENT_BENCH_FOLLOW=<rel_note>`: Ctrl-hover, missing targets and anchors;
///   `hover:<rel_note>`: XTEST hover size and wheel behavior; `click:<rel_note>`: an XTEST
///   Ctrl+click jump within the note leaves nothing selected.
///   Any text file can exercise URL underlines.
/// - `ACCENT_BENCH_OUTLINE=<rel_note>,<rel_other>`: caret following and edits;
///   `hold:<rel_note>`: 20 s XTEST probe; `index:<rel_code>`: indexed symbols; `hover`: the
///   numbers rows and thumbnails show under the XTEST pointer, in a scratch vault under `/tmp`.
/// - `ACCENT_BENCH_OCCUR=<rel_note>`: occurrence tags, colours and priorities.
///   Requires a scratch vault under `/tmp`.
/// - `ACCENT_BENCH_NUMBERS=<rel_note>,<rel_code>,<rel_note>`: line-number
///   preferences, hidden tabs and external config changes.
/// - `ACCENT_BENCH_THEME=<rel_note>`: theme changes and immediate tag colours.
///   Repeat with `ADW_DEBUG_COLOR_SCHEME=prefer-dark` for dark Solarized.
/// - `ACCENT_BENCH_REVEAL=<rel_note>`: temporary search/tag/line reveal.
/// - `ACCENT_BENCH_CLOSE=1`: cancelled dialogs and vault references after quit;
///   exits 1 if anything survives.
/// - `ACCENT_BENCH_CLIP=<rel_file>`: copy/cut, multi-file paste and link updates;
///   waits up to a minute per paste. `outside:<dir>`: external folder/file
///   paste, with empty `<dir>` meaning root. `stop:<dir>`: an external
///   paste stopped from the status bar.
/// - `ACCENT_BENCH_TRANSFER=<rel_pdf>`: remote open/download/upload byte counts, after a tab
///   closed a second into its download, which over a link slower than the file stops it.
///   `folder:<rel_dir>`: a host folder's Download… whole, again as "(2)", and stopped
///   (`files::bench_download_folder`).
/// - `ACCENT_BENCH_CARRY=<local vault>`: on a remote vault, rows carried to and from a second
///   window on the local vault, as another window's tree drop hands them over.
/// - `ACCENT_BENCH_ATTACH=<rel_note>,<rel_vault_png>,<rel_code>`: image paste/drop.
/// - `ACCENT_BENCH_PASTE=1`: formatted paste and Paste as Plain Text in a note, an org note, a code
///   tab, a note renamed between markdown and org, a notebook and a diagram, and a formatted drop
///   (`paste::bench_paste`).
/// - `ACCENT_BENCH_ANSWER=<rel_note>`: conflict responses and main-loop timing;
///   `same:<rel_note>`: etag-only change during typing; `doc:<rel_ipynb>,<rel_drawio>`: a
///   notebook's and a diagram's saves and reloads on a slow host (`answer::bench_answer_doc`).
/// - `ACCENT_BENCH_EXPORT=pdf:<rel_pdf>`: annotated export and print copy;
///   `note:<rel_note>`, `notebook:<rel_notebook>`: HTML export. Outputs use `$TMPDIR`.
///   `stall:<rel_note>,<rel_notebook>,<dir>[,flat]`: how long every export holds the main loop
///   and what the status bar and the progress bar above it say meanwhile, a large diagram it
///   writes into the vault exported and printed into `<dir>`, `flat` without its pictures,
///   and where the controls after the busy line were while each line was up
///   (`export::bench_export_stall`); `bar:<dir>`: the progress bar's gap above the status bar
///   over a scrolled note, pictured light and dark into `<dir>` (`export::bench_export_bar`).
/// - `ACCENT_BENCH_SAVE_AS=<rel_file>`: note/diagram/PDF/image Save As and errors.
/// - `ACCENT_BENCH_MENU=<rel_file>`: tree context menus and modifier selections;
///   `press:<rel_file>`: hold for XTEST Ctrl/Shift clicks, for example
///   `build-aux/xtest.py :99 "move X Y; keydown ctrl; down; up; keyup ctrl"`;
///   `hover:<rel_file>`: hover, clicks, the menu, F2, a drag, Delete and Reveal through XTEST,
///   `rel_file` in the root of a scratch vault it adds three files to (`folders::bench_hover`).
///   `menus:<rel_note>[:<dir>]`: tab icons, Reveal into unlisted folders, a tab double-clicked,
///   Open on a PDF, every file menu, Print from the tree, right-clicks with screenshots into
///   `<dir>`, in a scratch vault that is a repository of its own (`menus::bench_menus`).
///   `reveal:<rel>[,<rel>…]`: where each revealed row lands against the list's middle, a `!<rel>`
///   from the Search pane.
/// - `ACCENT_BENCH_TAGS=<rel_note>`: tag-list updates after edits.
/// - `ACCENT_BENCH_INFO=<rel>[,<rel>…]`: per-file Info sections; `terminal`
///   opens a shell instead.
/// - `ACCENT_BENCH_GOALS=<rel>:<line>:<col>[:<line>:<col>]`: Lean goals,
///   sidebar restoration and checking marks. Requires elan's Lean; excluded
///   from `make drills`.
/// - `ACCENT_BENCH_DEBUG=<rel>:<line>`: a debugpy session from a breakpoint on
///   `<line>` of the program `make drills` writes (`debug::bench_debug`).
/// - `ACCENT_BENCH_KERNEL=<rel>`: a Jupyter notebook it writes at `<rel>`, run on an ipykernel
///   (`kernel::bench_kernel`). Saves: a scratch vault under `/tmp`. `ACCENT_BENCH_KERNEL_SHOT=<png>`
///   adds a picture of the window while a cell's last outputs wait, dimmed, for its new ones.
///   `spec:<rel>`: notebooks on fake kernelspecs it writes into `JUPYTER_PATH`, a scratch
///   folder under `/tmp` (`kernel::bench_kernelspec`). `stuck:<rel>`: cells that leave the
///   kernel sending no output, which they say, and Restart Kernel there (`kernel::bench_kernel_stuck`).
/// - `ACCENT_BENCH_NOTEBOOK_DEBUG=<rel>`: a notebook it writes at `<rel>`, its cells debugged in
///   its ipykernel (`notebook_debug::bench_notebook_debug`). Saves: a scratch vault under `/tmp`.
/// - `ACCENT_BENCH_REPLACE=1`: Search-pane Replace All updates.
/// - `ACCENT_BENCH_FIND=<rel_note>`: query selection/history; `options`:
///   search toggles, invalid patterns and replacement captures in a temporary note; `compare`:
///   the matches painted on screen in the column the keyboard is in, of a comparison either side
///   the editor and of a staged change; `keys`: keys the query box binds, typed by XTEST before
///   the sliding bar has put the box on screen.
/// - `ACCENT_BENCH_DIAG=<rel_code_file>`: diagnostic expansion and line-end
///   truncation. Writes the file; use a scratch vault.
/// - `ACCENT_BENCH_QUICKFIX=<rel_c_file>,<ipynb>`: Quick Fix's menu and each kind of code
///   action, against `fake-lsp.py --actions`, and a note's Create note fix
///   (`quickfix::bench_quickfix`). Writes files; a scratch vault.
/// - `ACCENT_BENCH_SEARCH=<query>[:<n>]`: result refresh after external writes;
///   `type:<query>`: ranked timing; `walk:<query>`: All/unindexed timing; `answers:<q>;<q>;…`:
///   each whole query's rows and the main thread's CPU time per answer and frame;
///   `more:<query>[:<n>]`: expanded per-file results; `click:`: wait for XTEST;
///   `label:<query>` or `label:<query>:xml`: diagram-label navigation; `pdf:<word>`: a PDF's
///   page row, opened on its page with the match marked (writes a PDF; a scratch vault);
///   `seed:<rel_note>`: XTEST search/replace shortcuts and box focus;
///   `filter:[<query>;…]`: qualifier queries' pages, rows and counts (writes and removes a note).
/// - `ACCENT_BENCH_HIDDEN=1`: hidden-file visibility and git row colours.
/// - `ACCENT_BENCH_SORT=1`: the Files tree's sorts and folders among files; `shot:<dir>` the
///   Sort Files menu, light and dark; `focus`, then `startup`, where the keyboard goes round Sort
///   Files (`sort::bench_sort`).
/// - `ACCENT_BENCH_DANGLING=1`: links in the Files tree, one to nothing marked, an editor's lock
///   never listed, a link into the vault listed beside its file with a link drawn on it and one
///   to nothing listed so once its file appears; `<dir>` pictures the rows light and dark there
///   (`dangling::bench_dangling`). Writes into the vault.
/// - `ACCENT_BENCH_OUTSIDE=<dir>`: a folder outside the vault in the Files pane, listed, fresh,
///   opened from, searched and removed by its × through XTEST (`outside::bench_outside`). Writes
///   into `<dir>`.
/// - `ACCENT_BENCH_GRAPH=check:<rel>`, then `restored`: the Graph tab round `rel`, a press on
///   its nodes opening beside it, its menu, the vault's changes, find and the keys, and the tab
///   back with the session (`graph::bench_graph`). Writes into the vault, a scratch one. `time`:
///   the graph's first paint, settle, paints and main-loop stalls on the generated vault.
/// - `ACCENT_BENCH_RETYPE=1`: an open tab following a rename to another extension
///   (`retype::bench_retype`). Saves: a scratch vault under `/tmp`.
/// - `ACCENT_BENCH_UNFOLD=<rel>,<rel>,…`: folder expansion; `race:<dir>`,
///   `renew:<dir>`, `again:<dir>` and `tab:<rel>`: external unindexed changes;
///   `down:<rel>`: a remote tab's file rewritten while the link is down.
///   Changing modes write files; use a scratch vault.
/// - `ACCENT_BENCH_MOVE=<rel>,<rel>,…`: Move to… dialogs and refusal cases.
///   Requires a scratch vault under `/tmp`.
/// - `ACCENT_BENCH_DROP=out:<rel_file>,<rel_folder>`: what a row's drag offers other
///   applications, and XTEST drags of it the tree never takes as an import; moves the file.
///   `refer:1`: XTEST drags of rows into a note, a code file, a shell and a PDF, with and
///   without Shift (`refer::bench_refer`). Writes its files under `refer/`.
/// - `ACCENT_BENCH_SCROLL=<rel_dir>`: list scroll retention during vault/git
///   changes. Creates a repository; requires a scratch vault under `/tmp`.
/// - `ACCENT_BENCH_WHEEL=<rel>[,<rel>…]`: XTEST wheel notches, one Alt notch and a touchpad's
///   scroll over the note, its preview, each further file, the Files tree, the switcher and
///   Preferences, and how far each went (`wheel::bench_wheel`).
/// - `ACCENT_BENCH_DIAGRAM=<rel>`: diagram edits/save, creating a sample if
///   absent; `shot:<rel>:<dir>`: render pages; `export:<rel>:<dir>`: dark-theme
///   PDF/PNG/SVG export and print output; `sharp:<rel>`: an SVG picture's copies and a frame's
///   cost at 100, 200 and 400 %. `ACCENT_BENCH_DIAGRAM_SHOT=<png>` adds a picture
///   of the window (`diagram::bench_diagram`).
/// - `ACCENT_BENCH_DIAGRAM_NAV=spring:<rel>`: a diagram's pages turned by XTEST wheel notches,
///   pulled off their edge while edited and at once presented; `steady:<rel>`: the pages a steady
///   wheel reads through, fitted, presented and taller than the view, and Alt+wheel's; `find:<rel>`: its labels searched
///   in the find bar and a page gone to; `links:<rel>`: shapes' links shown and followed by XTEST
///   (`diagram_nav::bench_diagram_nav`). Writes `<rel>`.
/// - `ACCENT_BENCH_NOTEBOOK=<ipynb>,<marimo .py>,<long ipynb>`: outputs, cell edits with undo
///   and save, marimo kept as written, a long notebook's open time and memory, presentation
///   (`notebook::bench_notebook`). Saves: a scratch vault under `/tmp`. `look:<ipynb>:<dir>`:
///   pictures of it under Light and Dark at two zooms, the add strip shown, into `<dir>`.
///   `focus:<rel>`: a notebook it writes, its code cell given the keyboard before its first
///   layout, and the heights its editor takes over the layouts that follow.
/// - `ACCENT_BENCH_MOTION=<ipynb>,<folder>`: DESIGN.md's Motion sampled with animations on, then
///   off: a notebook's cell buttons, add strips, new cell and outputs, a Files-tree folder's arrow
///   and children and no turn while it scrolls, a progress bar and a Git spinner
///   (`motion::bench_motion`). Inserts a cell: a scratch vault under `/tmp`.
/// - `ACCENT_BENCH_NOTEBOOK_PAPER=<rel>,…`: each notebook's PDF through its tab's Export as PDF…,
///   read back (`notebook_paper::bench_notebook_paper`).
/// - `ACCENT_BENCH_NOTEBOOK_LSP=<ipynb>,<marimo .py>`: notebooks it writes, their code cells
///   answered by `build-aux/fake-lsp.py --notebook` (`notebook_lsp::bench_notebook_lsp`). Saves:
///   a scratch vault under `/tmp`.
/// - `ACCENT_BENCH_BIBLIOGRAPHY=1`: source-preserving edits, undo, manual transfer and sidebar visibility.
///   `time:<rel>`: rows built and main-loop time for an edit and a search of the bibliography
///   `rel`, the pane hidden and shown. Edits it; a scratch vault under `/tmp`.
/// - `ACCENT_BENCH_COLLAPSE=1`: responsive sidebar width and saved state.
/// - `ACCENT_BENCH_LAYOUT=<a>,<b>,<c>,<d>[,shell]`: save split layout and
///   active tab; `1`: inspect restored layout without saving; `pick:<rel>`,
///   `focus:<rel>`, `open:<rel>`: tab selection/focus/open during restore;
///   `quit`: quit during remote startup. Reuse scratch state for restoration.
/// - `ACCENT_BENCH_MINIMAP=<round>:<rel>`: minimap probes (`minimap::bench_minimap`).
/// - `ACCENT_BENCH_SHOT=<n>:<dir>`: README screenshot `n`, light and dark, into `<dir>`. Only
///   on the vault and launch `build-aux/screenshots.sh` makes (`make screenshots`).
pub fn install_bench_hooks(app: &Rc<App>) {
    loading::open_early(app);
    if let Some(ms) = std::env::var("ACCENT_BENCH_SLOW_READ")
        .ok()
        .and_then(|ms| ms.parse().ok())
    {
        SLOW_READ_MS.store(ms, std::sync::atomic::Ordering::Relaxed);
    }
    if let Some(ms) = std::env::var("ACCENT_BENCH_SLOW_GIT")
        .ok()
        .and_then(|ms| ms.parse().ok())
    {
        SLOW_GIT_MS.store(ms, std::sync::atomic::Ordering::Relaxed);
    }
    if std::env::var_os("ACCENT_BENCH_FAIL_GIT_LOG").is_some() {
        FAIL_GIT_LOG.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    if std::env::var_os("ACCENT_BENCH_FAIL_GIT_READ").is_some() {
        FAIL_GIT_READ.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    if std::env::var_os("ACCENT_BENCH_BIBLIOGRAPHY").is_some() {
        scratch_only(app, "ACCENT_BENCH_BIBLIOGRAPHY");
        crate::bibliography::bench::run(app);
        return;
    }
    if let Ok(arg) = std::env::var("ACCENT_BENCH_PREVIEW") {
        return native::bench_preview(app, &arg);
    }
    if let Ok(arg) = std::env::var("ACCENT_BENCH_PAPER") {
        return paper::bench_paper(app, &arg);
    }
    if let Ok(rels) = std::env::var("ACCENT_BENCH_NOTEBOOK_PAPER") {
        return notebook_paper::bench_notebook_paper(app, &rels);
    }
    if std::env::var_os("ACCENT_BENCH_ANIMATION").is_some() {
        return animation::bench_animation(app);
    }
    if let Ok(step) = std::env::var("ACCENT_BENCH_EDITOR") {
        return terminal_editor::bench_editor(app, &step);
    }
    if let Ok(arg) = std::env::var("ACCENT_BENCH_SORT") {
        return sort::bench_sort(app, &arg);
    }
    if let Ok(arg) = std::env::var("ACCENT_BENCH_DANGLING") {
        return dangling::bench_dangling(app, &arg);
    }
    if let Ok(dir) = std::env::var("ACCENT_BENCH_OUTSIDE") {
        return outside::bench_outside(app, &dir);
    }
    if let Ok(arg) = std::env::var("ACCENT_BENCH_GRAPH") {
        return graph::bench_graph(app, &arg);
    }
    if std::env::var_os("ACCENT_BENCH_COAST").is_some() {
        return coast::bench_coast(app);
    }
    if std::env::var_os("ACCENT_BENCH_STICKY").is_some() {
        scratch_only(app, "ACCENT_BENCH_STICKY");
        return sticky::bench_sticky(app);
    }
    if std::env::var_os("ACCENT_BENCH_RETYPE").is_some() {
        scratch_only(app, "ACCENT_BENCH_RETYPE");
        return retype::bench_retype(app);
    }
    let expand = std::env::var("ACCENT_BENCH_EXPAND").ok();
    let minimap = std::env::var("ACCENT_BENCH_MINIMAP").ok();
    let switcher = std::env::var("ACCENT_BENCH_SWITCHER").ok();
    let style = std::env::var("ACCENT_BENCH_STYLE").ok();
    let git = std::env::var("ACCENT_BENCH_GIT").ok();
    let keys = std::env::var("ACCENT_BENCH_KEYS").ok();
    let chrome = std::env::var("ACCENT_BENCH_CHROME").ok();
    let templates = std::env::var("ACCENT_BENCH_TEMPLATE").is_ok();
    let paths = std::env::var("ACCENT_BENCH_PATHS").is_ok();
    let panes = std::env::var("ACCENT_BENCH_PANES").ok();
    let shell_keys = std::env::var("ACCENT_BENCH_SHELL_KEYS").is_ok();
    let term = std::env::var("ACCENT_BENCH_TERM").is_ok();
    let links = std::env::var("ACCENT_BENCH_LINKS").is_ok();
    let hold = std::env::var("ACCENT_BENCH_HOLD").ok();
    let user_commands = std::env::var("ACCENT_BENCH_COMMANDS").ok();
    let picture = std::env::var("ACCENT_BENCH_IMAGE").ok();
    let image_look = std::env::var("ACCENT_BENCH_IMAGE_LOOK").ok();
    let preview_look = std::env::var("ACCENT_BENCH_PREVIEW_LOOK").ok();
    let compare = std::env::var("ACCENT_BENCH_COMPARE").ok();
    let memory = std::env::var("ACCENT_BENCH_MEMORY").ok();
    let pdf = std::env::var("ACCENT_BENCH_PDF").ok();
    let drawing = std::env::var("ACCENT_BENCH_DRAWING").ok();
    let tabs = std::env::var("ACCENT_BENCH_TABS").ok();
    let occur = std::env::var("ACCENT_BENCH_OCCUR").ok();
    let suggest = std::env::var("ACCENT_BENCH_SUGGEST").ok();
    let complete = std::env::var("ACCENT_BENCH_COMPLETE").ok();
    let theme = std::env::var("ACCENT_BENCH_THEME").ok();
    let numbers = std::env::var("ACCENT_BENCH_NUMBERS").ok();
    let reveal = std::env::var("ACCENT_BENCH_REVEAL").ok();
    let follow = std::env::var("ACCENT_BENCH_FOLLOW").ok();
    let outline = std::env::var("ACCENT_BENCH_OUTLINE").ok();
    let close = std::env::var("ACCENT_BENCH_CLOSE").is_ok();
    let hidden = std::env::var("ACCENT_BENCH_HIDDEN").is_ok();
    let layout = std::env::var("ACCENT_BENCH_LAYOUT").ok();
    let collapse = std::env::var("ACCENT_BENCH_COLLAPSE").is_ok();
    let diagram = std::env::var("ACCENT_BENCH_DIAGRAM").ok();
    let diagram_nav = std::env::var("ACCENT_BENCH_DIAGRAM_NAV").ok();
    let notebook = std::env::var("ACCENT_BENCH_NOTEBOOK").ok();
    let motion = std::env::var("ACCENT_BENCH_MOTION").ok();
    let notebook_lsp = std::env::var("ACCENT_BENCH_NOTEBOOK_LSP").ok();
    let clip = std::env::var("ACCENT_BENCH_CLIP").ok();
    let transfer = std::env::var("ACCENT_BENCH_TRANSFER").ok();
    let carry = std::env::var("ACCENT_BENCH_CARRY").ok();
    let menu = std::env::var("ACCENT_BENCH_MENU").ok();
    let drop = std::env::var("ACCENT_BENCH_DROP").ok();
    let watch = std::env::var("ACCENT_BENCH_WATCH").ok();
    let tags = std::env::var("ACCENT_BENCH_TAGS").ok();
    let replace = std::env::var("ACCENT_BENCH_REPLACE").is_ok();
    let info = std::env::var("ACCENT_BENCH_INFO").ok();
    let goals = std::env::var("ACCENT_BENCH_GOALS").ok();
    let debug = std::env::var("ACCENT_BENCH_DEBUG").ok();
    let kernel = std::env::var("ACCENT_BENCH_KERNEL").ok();
    let notebook_debug = std::env::var("ACCENT_BENCH_NOTEBOOK_DEBUG").ok();
    let search = std::env::var("ACCENT_BENCH_SEARCH").ok();
    let find = std::env::var("ACCENT_BENCH_FIND").ok();
    let diag = std::env::var("ACCENT_BENCH_DIAG").ok();
    let quickfix = std::env::var("ACCENT_BENCH_QUICKFIX").ok();
    let save_as = std::env::var("ACCENT_BENCH_SAVE_AS").ok();
    let attach = std::env::var("ACCENT_BENCH_ATTACH").ok();
    let pasting = std::env::var("ACCENT_BENCH_PASTE").is_ok();
    let answer = std::env::var("ACCENT_BENCH_ANSWER").ok();
    let export = std::env::var("ACCENT_BENCH_EXPORT").ok();
    let scroll = std::env::var("ACCENT_BENCH_SCROLL").ok();
    let moving = std::env::var("ACCENT_BENCH_MOVE").ok();
    let unfold = std::env::var("ACCENT_BENCH_UNFOLD").ok();
    let shot = std::env::var("ACCENT_BENCH_SHOT").ok();
    let wheel = std::env::var("ACCENT_BENCH_WHEEL").ok();
    if expand.is_none()
        && unfold.is_none()
        && scroll.is_none()
        && wheel.is_none()
        && moving.is_none()
        && attach.is_none()
        && !pasting
        && answer.is_none()
        && export.is_none()
        && save_as.is_none()
        && find.is_none()
        && diag.is_none()
        && quickfix.is_none()
        && tags.is_none()
        && !replace
        && info.is_none()
        && goals.is_none()
        && debug.is_none()
        && kernel.is_none()
        && notebook_debug.is_none()
        && search.is_none()
        && clip.is_none()
        && transfer.is_none()
        && carry.is_none()
        && menu.is_none()
        && drop.is_none()
        && watch.is_none()
        && diagram.is_none()
        && diagram_nav.is_none()
        && notebook.is_none()
        && motion.is_none()
        && notebook_lsp.is_none()
        && switcher.is_none()
        && style.is_none()
        && panes.is_none()
        && compare.is_none()
        && memory.is_none()
        && pdf.is_none()
        && drawing.is_none()
        && tabs.is_none()
        && occur.is_none()
        && suggest.is_none()
        && complete.is_none()
        && theme.is_none()
        && numbers.is_none()
        && reveal.is_none()
        && follow.is_none()
        && outline.is_none()
        && layout.is_none()
        && !collapse
        && git.is_none()
        && keys.is_none()
        && chrome.is_none()
        && !templates
        && !paths
        && !shell_keys
        && !term
        && !links
        && hold.is_none()
        && user_commands.is_none()
        && picture.is_none()
        && image_look.is_none()
        && preview_look.is_none()
        && !close
        && !hidden
        && minimap.is_none()
        && shot.is_none()
    {
        return;
    }
    // Not after the first frame: a restore has landed every tab by then.
    if let Some(arg) = layout.as_deref().filter(|arg| arg.contains(':')) {
        return bench_layout_pick(app, arg);
    }
    let app = app.clone();
    // After the first frame, so widget realisation is not counted in the numbers.
    glib::timeout_add_local_once(Duration::from_millis(400), move || {
        if let Some(arg) = shot {
            return shots::bench_shot(&app, &arg);
        }
        if let Some(rels) = panes {
            return bench_panes(&app, &rels);
        }
        if let Some(arg) = layout {
            return bench_layout(&app, &arg);
        }
        if collapse {
            return bench_collapse(&app);
        }
        if let Some(arg) = minimap {
            return bench_minimap(&app, &arg);
        }
        if let Some(arg) = memory {
            return memory::bench_memory(&app, &arg);
        }
        if let Some(rel) = compare {
            // These make a repository in the vault root, or stage and commit in the one there.
            if [
                "lines:", "row:", "left:", "pads:", "clicks", "typing:", "session:", "merge:",
                "drawing:",
            ]
            .iter()
            .any(|mode| rel.starts_with(mode))
            {
                own_repository_only(&app, "ACCENT_BENCH_COMPARE");
            }
            if let Some(rel) = rel.strip_prefix("lines:") {
                return bench_compare_lines(&app, rel);
            }
            if let Some(arg) = rel.strip_prefix("session:") {
                return bench_compare_session(&app, arg);
            }
            if let Some(rel) = rel.strip_prefix("row:") {
                return bench_compare_row(&app, rel);
            }
            if let Some(rel) = rel.strip_prefix("drawing:") {
                return bench_compare_drawing(&app, rel);
            }
            if let Some(rel) = rel.strip_prefix("pick:") {
                return bench_compare_pick(&app, rel);
            }
            if rel == "clicks" {
                return bench_compare_clicks(&app);
            }
            if rel == "released" {
                return bench_compare_released(&app);
            }
            if let Some(rel) = rel.strip_prefix("stale:") {
                return bench_compare_stale(&app, rel);
            }
            if let Some(rel) = rel.strip_prefix("diag:") {
                return bench_compare_diag(&app, rel);
            }
            if let Some(rel) = rel.strip_prefix("gutter:") {
                return bench_compare_gutter(&app, rel);
            }
            if let Some(rel) = rel.strip_prefix("conflict:") {
                return bench_compare_conflict(&app, rel);
            }
            if let Some(rel) = rel.strip_prefix("left:") {
                return bench_compare_left(&app, rel);
            }
            if let Some(rel) = rel.strip_prefix("folds:") {
                return bench_compare_folds(&app, rel);
            }
            if let Some(rel) = rel.strip_prefix("gap:") {
                return bench_compare_gap(&app, rel);
            }
            if let Some(rel) = rel.strip_prefix("page:") {
                return bench_compare_page(&app, rel);
            }
            if let Some(rel) = rel.strip_prefix("press:") {
                return bench_compare_press(&app, rel);
            }
            if let Some(rel) = rel.strip_prefix("reader:") {
                return bench_compare_reader(&app, rel);
            }
            if let Some(rel) = rel.strip_prefix("merge:") {
                return bench_compare_merge(&app, rel);
            }
            if let Some(rel) = rel.strip_prefix("unfold:") {
                return bench_compare_unfold(&app, rel);
            }
            if let Some(rel) = rel.strip_prefix("runaway:") {
                return bench_compare_runaway(&app, rel);
            }
            if let Some(rel) = rel.strip_prefix("typing:") {
                return bench_compare_typing(&app, rel);
            }
            if let Some(rel) = rel.strip_prefix("large:") {
                return bench_compare_large(&app, rel);
            }
            return match rel.strip_prefix("pads:") {
                Some(rel) => bench_compare_pads(&app, rel),
                None => bench_compare(&app, &rel),
            };
        }
        if let Some(rel) = pdf {
            if let Some(rel) = rel.strip_prefix("pages:") {
                return bench_pdf_pages(&app, rel);
            }
            if let Some(arg) = rel.strip_prefix("insert:") {
                return bench_pdf_insert(&app, arg);
            }
            if let Some(arg) = rel.strip_prefix("bookmarks:") {
                return bench_pdf_bookmarks(&app, arg);
            }
            if let Some(rel) = rel.strip_prefix("strip:") {
                return bench_pdf_strip(&app, rel);
            }
            if let Some(rel) = rel.strip_prefix("render:") {
                return bench_pdf_render(&app, rel);
            }
            if let Some(arg) = rel.strip_prefix("zoom:") {
                return pdf_zoom::run(&app, arg);
            }
            if let Some(rel) = rel.strip_prefix("pinch:") {
                return pdf_zoom::pinch(&app, rel);
            }
            if rel == "loupe" {
                return pdf_loupe::run(&app);
            }
            if rel == "form" {
                return pdf_form::bench_pdf_form(&app);
            }
            if rel == "reread" {
                return pdf_reread::bench_pdf_reread(&app);
            }
            if rel == "turned" {
                return pdf_turned::bench_pdf_turned(&app);
            }
            if rel == "windows" {
                return pdf_windows::bench_pdf_windows(&app);
            }
            if rel == "words" {
                return pdf_words::run(&app);
            }
            if let Some(rel) = rel.strip_prefix("scroll:") {
                return pdf_scroll::run(&app, rel);
            }
            if let Some(arg) = rel.strip_prefix("broken:") {
                return bench_pdf_broken(&app, arg);
            }
            if let Some(arg) = rel.strip_prefix("deep:") {
                return bench_pdf_deep(&app, arg);
            }
            if let Some(rel) = rel.strip_prefix("failed:") {
                return bench_pdf_failed(&app, rel);
            }
            if let Some(rel) = rel.strip_prefix("dropped:") {
                return bench_pdf_dropped(&app, rel);
            }
            if let Some(rel) = rel.strip_prefix("renaming:") {
                return bench_pdf_renaming(&app, rel);
            }
            if let Some(rel) = rel.strip_prefix("closed:") {
                return bench_pdf_closed(&app, rel);
            }
            if let Some(arg) = rel.strip_prefix("deleted:") {
                return bench_pdf_deleted(&app, arg);
            }
            if let Some(rel) = rel.strip_prefix("comments:") {
                return bench_pdf_comments(&app, rel);
            }
            if let Some(rel) = rel.strip_prefix("hover:") {
                return pdf_hover::bench_pdf_hover(&app, rel);
            }
            if let Some(rel) = rel.strip_prefix("walk:") {
                return pdf_outline::bench_pdf_walk(&app, rel);
            }
            if let Some(arg) = rel.strip_prefix("pen:") {
                return pdf_draw::bench_pdf_pen(&app, arg);
            }
            if let Some(rel) = rel.strip_prefix("ring:") {
                return pdf_draw::bench_pdf_ring(&app, rel);
            }
            if rel == "ring-panes" {
                return pdf_draw::bench_ring_panes(&app);
            }
            if let Some(rel) = rel.strip_prefix("text:") {
                return pdf_text::bench_pdf_text(&app, rel);
            }
            if let Some(arg) = rel.strip_prefix("select:") {
                return pdf_select::bench_pdf_select(&app, arg);
            }
            if let Some(rel) = rel.strip_prefix("picture:") {
                return pdf_picture::bench_pdf_picture(&app, rel);
            }
            if let Some(rel) = rel.strip_prefix("synctex:") {
                return synctex::bench_synctex(&app, rel);
            }
            return match rel.strip_prefix("stale:") {
                Some(rel) => bench_pdf_stale(&app, rel),
                None => bench_pdf(&app, &rel),
            };
        }
        if let Some(arg) = drawing {
            return match arg.strip_prefix("sketch:") {
                Some(rel) => bench_sketch(&app, rel),
                None => bench_drawing(&app, arg == "file"),
            };
        }
        if let Some(rel) = transfer {
            return match rel.strip_prefix("folder:") {
                Some(dir) => bench_download_folder(&app, dir),
                None => bench_transfer(&app, &rel),
            };
        }
        if let Some(local) = carry {
            return bench_carry(&app, &local);
        }
        if let Some(rel) = clip {
            if let Some(dir) = rel.strip_prefix("outside:") {
                return bench_clip_outside(&app, dir);
            }
            if let Some(dir) = rel.strip_prefix("stop:") {
                return bench_clip_stop(&app, dir);
            }
            return bench_clip(&app, &rel);
        }
        if let Some(rel) = save_as {
            return bench_save_as(&app, &rel);
        }
        if let Some(arg) = export {
            return bench_export(&app, &arg);
        }
        if let Some(arg) = attach {
            return bench_attach(&app, &arg);
        }
        if pasting {
            return paste::bench_paste(&app);
        }
        if let Some(rel) = answer.as_deref().and_then(|a| a.strip_prefix("same:")) {
            return bench_answer_same(&app, rel);
        }
        if let Some(rels) = answer.as_deref().and_then(|a| a.strip_prefix("doc:")) {
            return bench_answer_doc(&app, rels);
        }
        if let Some(rel) = answer {
            return bench_answer(&app, &rel);
        }
        if let Some(rels) = info {
            return bench_info(&app, &rels);
        }
        if let Some(arg) = goals {
            return bench_goals(&app, &arg);
        }
        if let Some(arg) = debug {
            return debug::bench_debug(&app, &arg);
        }
        if let Some(rel) = kernel {
            return kernel::bench_kernel(&app, &rel);
        }
        if let Some(rel) = notebook_debug {
            return notebook_debug::bench_notebook_debug(&app, &rel);
        }
        if let Some(rel) = tags {
            return bench_tags(&app, &rel);
        }
        if replace {
            return bench_replace(&app);
        }
        if let Some(query) = search {
            return bench_search(&app, &query);
        }
        if let Some(rel) = find {
            return bench_find(&app, &rel);
        }
        if let Some(rel) = diag {
            return bench_diagnostics(&app, &rel);
        }
        if let Some(rel) = quickfix {
            return quickfix::bench_quickfix(&app, &rel);
        }
        if let Some(rel) = menu {
            if let Some(rel) = rel.strip_prefix("press:") {
                return bench_menu_press(&app, rel);
            }
            return bench_menu(&app, &rel);
        }
        if let Some(arg) = drop {
            if let Some(arg) = arg.strip_prefix("out:") {
                return bench_drag_out(&app, arg);
            }
            if let Some(arg) = arg.strip_prefix("refer:") {
                return refer::bench_refer(&app, arg);
            }
            return bench_drop(&app, &arg);
        }
        if let Some(arg) = watch {
            return bench_watch(&app, &arg);
        }
        if let Some(arg) = diagram {
            return bench_diagram(&app, &arg);
        }
        if let Some(arg) = diagram_nav {
            return diagram_nav::bench_diagram_nav(&app, &arg);
        }
        if let Some(arg) = notebook {
            return bench_notebook(&app, &arg);
        }
        if let Some(arg) = motion {
            return motion::bench_motion(&app, &arg);
        }
        if let Some(arg) = notebook_lsp {
            return notebook_lsp::bench_notebook_lsp(&app, &arg);
        }
        if let Some(rel) = wheel {
            return wheel::bench_wheel(&app, &rel);
        }
        if let Some(dir) = scroll {
            own_repository_only(&app, "ACCENT_BENCH_SCROLL");
            return bench_scroll(&app, &dir);
        }
        if let Some(rels) = moving {
            return bench_move(&app, &rels);
        }
        if let Some(dirs) = unfold {
            return bench_unfold(&app, &dirs);
        }
        if let Some(rels) = tabs {
            if let Some(rels) = rels.strip_prefix("pin:") {
                return bench_pin(&app, rels);
            }
            if rels == "pins" {
                return bench_pins_restored(&app);
            }
            if rels == "commands" {
                return listed::bench_listed(&app);
            }
            if rels == "opens" {
                return opens::bench_opens(&app);
            }
            if rels == "loading" {
                return loading::bench_loading(&app);
            }
            if let Some(rels) = rels.strip_prefix("opening:") {
                return loading::bench_opening(&app, rels);
            }
            if let Some(rels) = rels.strip_prefix("pinwin:") {
                return bench_pin_window(&app, rels);
            }
            if let Some(keys) = rels.strip_prefix("reload:") {
                return bench_reload(&app, keys);
            }
            if let Some(rels) = rels.strip_prefix("apart:") {
                return bench_apart(&app, rels);
            }
            if let Some(rels) = rels.strip_prefix("cycle:") {
                return bench_cycle(&app, rels);
            }
            if let Some(rels) = rels.strip_prefix("back:") {
                return bench_back(&app, rels);
            }
            if let Some(rels) = rels.strip_prefix("tree:") {
                return bench_tree(&app, rels);
            }
            if let Some(rels) = rels.strip_prefix("edited:") {
                return panes::bench_edited(&app, rels);
            }
            if let Some(pdf) = rels.strip_prefix("loose:") {
                return loose::bench_loose(&app, pdf);
            }
            if let Some(rels) = rels.strip_prefix("toggle:") {
                return toggle::bench_toggle(&app, rels);
            }
            return bench_tabs(&app, &rels);
        }
        if let Some(rel) = occur {
            scratch_only(&app, "ACCENT_BENCH_OCCUR");
            return bench_occurrences(&app, &rel);
        }
        if let Some(arg) = suggest {
            if let Some(rel) = arg.strip_prefix("escape:") {
                scratch_only(&app, "ACCENT_BENCH_SUGGEST");
                return suggest::bench_suggest_escape(&app, rel);
            }
            if let Some(rel) = arg.strip_prefix("ghost:") {
                return suggest::bench_suggest_ghost(&app, rel);
            }
            if let Some(rel) = arg.strip_prefix("words:") {
                scratch_only(&app, "ACCENT_BENCH_SUGGEST");
                return suggest::bench_suggest_words(&app, rel);
            }
            return bench_quit(&app);
        }
        if let Some(arg) = complete {
            return complete::bench_complete(&app, &arg);
        }
        if let Some(rel) = theme {
            return bench_theme(&app, &rel);
        }
        if let Some(rels) = numbers {
            return bench_numbers(&app, &rels);
        }
        if let Some(rel) = reveal {
            return bench_reveal(&app, &rel);
        }
        if let Some(rel) = follow {
            return bench_follow(&app, &rel);
        }
        if let Some(arg) = outline {
            return bench_outline(&app, &arg);
        }
        if shell_keys {
            return bench_shell_keys(&app);
        }
        if term {
            return bench_term(&app);
        }
        if links {
            return bench_links(&app);
        }
        if let Some(step) = hold {
            return bench_hold(&app, &step);
        }
        if let Some(step) = user_commands {
            return bench_commands(&app, &step);
        }
        if let Some(arg) = picture {
            return bench_image(&app, &arg);
        }
        if let Some(rels) = image_look {
            return bench_image_look(&app, &rels);
        }
        if let Some(rel) = preview_look {
            return bench_preview_look(&app, &rel);
        }
        if close {
            return bench_close(&app);
        }
        if hidden {
            return bench_hidden(&app);
        }
        if paths {
            return bench_paths(&app);
        }
        if templates {
            return bench_templates(&app);
        }
        if let Some(notes) = chrome {
            if let Some(rels) = notes.strip_prefix("keys:") {
                return bench_chrome_keys(&app, rels);
            }
            if let Some(rels) = notes.strip_prefix("find:") {
                return bench_chrome_find(&app, rels);
            }
            if let Some(rels) = notes.strip_prefix("present:") {
                return present::bench_present(&app, rels);
            }
            if notes == "laser" {
                return present::bench_laser(&app);
            }
            if notes == "paging" {
                return present::bench_paging(&app);
            }
            if notes == "toasts" {
                return toasts::bench_toasts(&app);
            }
            return bench_chrome(&app, &notes);
        }
        if let Some(arg) = keys {
            if let Some(rel) = arg.strip_prefix("occur:") {
                return bench_occurrence_keys(&app, rel);
            }
            if let Some(rel) = arg.strip_prefix("box:") {
                return bench_box_drag(&app, rel);
            }
            if let Some(rel) = arg.strip_prefix("menu:") {
                return bench_menu_caret(&app, rel);
            }
            if let Some(rels) = arg.strip_prefix("surfaces:") {
                return surfaces::bench_surfaces(&app, rels);
            }
            return match arg.as_str() {
                "1" => bench_keys(&app),
                rel => bench_list(&app, rel),
            };
        }
        if let Some(arg) = git {
            own_repository_only(&app, "ACCENT_BENCH_GIT");
            if let Some(phase) = arg.strip_prefix("close:") {
                return bench_git_close(&app, phase);
            }
            if let Some(rel) = arg.strip_prefix("markers:") {
                return bench_git_markers(&app, rel);
            }
            if let Some(rel) = arg.strip_prefix("refresh:") {
                return bench_git_refresh(&app, rel);
            }
            return match (arg.strip_prefix("press:"), arg.as_str()) {
                (Some(path), _) => bench_git_press(&app, path),
                (None, "init") => bench_git_init(&app, false),
                (None, "init:command") => bench_git_init(&app, true),
                (None, "sync") => bench_git_sync_over_fetch(&app),
                (None, "rebase") => bench_git_rebase(&app),
                (None, "focus") => bench_git_focus(&app),
                (None, "scroll") => bench_git_scroll(&app),
                (None, "commit") => bench_git_commit_focus(&app),
                (None, "switch") => bench_git_switch(&app),
                (None, "branch") => bench_git_branch(&app),
                (None, "syncall") => bench_git_sync_all(&app),
                (None, "log_failed") => bench_git_log_failed(&app),
                _ => bench_git(&app),
            };
        }
        if let Some(rel) = style {
            scratch_only(&app, "ACCENT_BENCH_STYLE");
            if let Some(rel) = rel.strip_prefix("blocks:") {
                return blocks::bench_blocks(&app, rel);
            }
            if let Some(rel) = rel.strip_prefix("dragfold:") {
                return bench_drag_fold(&app, rel);
            }
            if let Some(rel) = rel.strip_prefix("seam:") {
                return bench_seam(&app, rel);
            }
            if let Some(rel) = rel.strip_prefix("listing:") {
                return bench_listing(&app, rel);
            }
            if let Some(rel) = rel.strip_prefix("typing:") {
                return bench_typing(&app, rel);
            }
            return match rel.strip_prefix("wrap:") {
                Some(rels) => bench_wrap(&app, rels),
                None => bench_style(&app, &rel),
            };
        }
        if let Some(rel) = expand {
            bench_expand(&app, &rel);
        }
        let Some(query) = switcher else {
            bench_quit(&app);
            return;
        };
        if let Some(rels) = query.strip_prefix("dismiss:") {
            return dismiss::bench_dismiss(&app, rels);
        }
        if let Some(arg) = query.strip_prefix("recent:") {
            return recent::bench_recent(&app, arg);
        }
        if let Some(arg) = query.strip_prefix("opening:") {
            return recent::bench_opening(&app, arg);
        }
        if query == "forget" {
            return recent::bench_forget(&app);
        }
        if let Some(rel) = query.strip_prefix("ignored:") {
            return ignored::bench_ignored(&app, rel);
        }
        if let Some(rels) = query.strip_prefix("goto:") {
            return goto::bench_goto(&app, rels);
        }
        if let Some(query) = query.strip_prefix("early:") {
            return corpus::bench_early(&app, query);
        }
        if let Some(query) = query.strip_prefix("symbol:") {
            return symbols::bench_symbol(&app, query);
        }
        if let Some(arg) = query.strip_prefix("typed:") {
            return typed::bench_typed(&app, arg);
        }
        if query == "prefs" {
            return bench_prefs(&app);
        }
        let t0 = Instant::now();
        let _ = WidgetExt::activate_action(&app.window, "win.palette-files", None);
        println!("bench switcher_open_ms {:.1}", ms_since(t0));

        // A query of "1" just means "open it"; anything else is typed into the entry so the
        // debounce, the lazy corpus load and the match all get exercised.
        let entry = (query != "1")
            .then(|| {
                app.window
                    .visible_dialog()
                    .and_then(|d| find_search_entry(d.upcast_ref()))
            })
            .flatten();
        let Some(entry) = entry else {
            bench_quit(&app);
            return;
        };
        let t1 = Instant::now();
        entry.set_text(&query);
        // Debounced, so the keystroke itself must return immediately.
        println!("bench switcher_keystroke_ms {:.1}", ms_since(t1));
        // Long enough for GtkSearchEntry's own ~150 ms delay plus our 50 ms debounce.
        glib::timeout_add_local_once(Duration::from_millis(1500), move || {
            bench_switcher_rows(&app);
            bench_quit(&app)
        });
    });
}

/// The main thread's CPU time in nanoseconds, which another process taking the core does not
/// inflate as it does a wall-clock time.
fn cpu() -> u64 {
    std::fs::read_to_string("/proc/thread-self/schedstat")
        .ok()
        .and_then(|s| s.split_whitespace().next()?.parse::<u64>().ok())
        .unwrap_or(0)
}

/// Time five Preferences presentations, the fourth after another vault was opened, which needs no
/// new page, and the fifth after a value it shows moved: `open_ms`, `first_frame_ms`, frame count,
/// `worst_frame_ms`, total `layout_ms` and median `paint_ms`. Cairo paints the
/// whole window in software under Xvfb. Verify external config changes update
/// the retained dialog while closed or open, and Restore Defaults reuses it.
fn bench_prefs(app: &Rc<App>) {
    /// libadwaita's floating dialog takes 300 ms to present; a little more catches its last frame.
    const ANIMATION: Duration = Duration::from_millis(400);
    let app = app.clone();
    glib::spawn_future_local(async move {
        glib::timeout_future(Duration::from_millis(1500)).await;
        let Some(clock) = app.window.frame_clock() else {
            return bench_quit(&app);
        };
        for round in 0..5 {
            // The fourth opening follows a change the dialog does not show, another vault opened,
            // and the fifth one it does, as Toggle Minimap is.
            if round == 3 {
                app.config
                    .borrow_mut()
                    .touch_recent(Path::new("/tmp/accent-bench-other"));
            }
            if round == 4 {
                let minimap = app.config.borrow().minimap;
                app.config.borrow_mut().minimap = !minimap;
            }
            // Each phase's end, by its first letter: connected after GTK's own handlers, so an
            // update's mark is where the frame's styling and layout start, a layout's where they
            // end and its painting starts, and a paint's where that ends.
            let marks = Rc::new(RefCell::new(Vec::new()));
            let mark = |phase: char| {
                let marks = marks.clone();
                move |_: &gdk::FrameClock| marks.borrow_mut().push((phase, Instant::now(), cpu()))
            };
            let handlers = [
                clock.connect_update(mark('u')),
                clock.connect_layout(mark('l')),
                clock.connect_paint(mark('p')),
            ];
            let (t0, cpu0) = (Instant::now(), cpu());
            let _ = WidgetExt::activate_action(&app.window, "win.preferences", None);
            let (open, open_cpu) = (ms_since(t0), (cpu() - cpu0) as f64 / 1e6);
            glib::timeout_future(ANIMATION).await;
            let animation_cpu = (cpu() - cpu0) as f64 / 1e6;
            for handler in handlers {
                clock.disconnect(handler);
            }
            let ms = |a: Instant, b: Instant| (b - a).as_secs_f64() * 1000.0;
            let marks = marks.take();
            let between = |from: char, to: char| -> Vec<f64> {
                marks
                    .windows(2)
                    .filter(|w| w[0].0 == from && w[1].0 == to)
                    .map(|w| ms(w[0].1, w[1].1))
                    .collect()
            };
            let paints: Vec<Instant> = marks.iter().filter(|m| m.0 == 'p').map(|m| m.1).collect();
            let first = paints.first().map_or(f64::NAN, |&t| ms(t0, t));
            let first_cpu =
                (marks.iter().find(|m| m.0 == 'p')).map_or(f64::NAN, |m| (m.2 - cpu0) as f64 / 1e6);
            let gap = paints
                .windows(2)
                .map(|w| ms(w[0], w[1]))
                .fold(0.0, f64::max);
            let mut painting = between('l', 'p');
            painting.sort_by(f64::total_cmp);
            println!(
                "bench prefs round={round} open_ms={open:.1} first_frame_ms={first:.1} \
                 frames={} worst_frame_ms={gap:.1} layout_ms={:.1} paint_ms={:.1} \
                 open_cpu_ms={open_cpu:.1} first_frame_cpu_ms={first_cpu:.1} \
                 cpu_ms={animation_cpu:.1}",
                paints.len(),
                between('u', 'l').iter().sum::<f64>(),
                painting
                    .get(painting.len() / 2)
                    .copied()
                    .unwrap_or(f64::NAN),
            );
            if let Some(dialog) = app.window.visible_dialog() {
                dialog.force_close();
            }
            glib::timeout_future(Duration::from_millis(800)).await;
        }
        let column_width = |app: &Rc<App>| {
            app.window
                .visible_dialog()
                .and_then(|d| {
                    find_widget(d.upcast_ref(), &|w| {
                        w.downcast_ref::<adw::SpinRow>()
                            .is_some_and(|row| row.title() == "Column Width")
                    })
                })
                .and_downcast::<adw::SpinRow>()
                .map_or(0.0, |row| row.value())
        };
        for (case, width) in [("closed", 70), ("open", 80)] {
            let mut edited = app.config.borrow().clone();
            edited.column_width = width;
            if let Err(e) = edited.write(&accent_core::config::config_path()) {
                eprintln!("writing config.toml: {e:#}");
            }
            // The watcher's news, and its taking the file in.
            glib::timeout_future(Duration::from_millis(1500)).await;
            if case == "closed" {
                let _ = WidgetExt::activate_action(&app.window, "win.preferences", None);
                glib::timeout_future(ANIMATION).await;
            }
            println!(
                "bench prefs_edited {case} wrote={width} shows={}",
                column_width(&app)
            );
        }
        // Restore Defaults, answered: a page of defaults in the same dialog.
        let before = app.window.visible_dialog();
        let restore = before.as_ref().and_then(|d| {
            find_widget(d.upcast_ref(), &|w| {
                w.downcast_ref::<adw::ButtonRow>()
                    .is_some_and(|row| row.title() == "Restore Defaults")
            })
        });
        if let Some(row) = restore {
            row.emit_by_name::<()>("activated", &[]);
        }
        glib::timeout_future(Duration::from_millis(500)).await;
        if let Some(alert) = app
            .window
            .visible_dialog()
            .and_downcast::<adw::AlertDialog>()
        {
            alert.emit_by_name::<()>("response", &[&crate::dialogs::CONFIRM]);
            alert.close();
        }
        glib::timeout_future(ANIMATION).await;
        println!(
            "bench prefs_restored same_dialog={} shows={}",
            app.window.visible_dialog() == before,
            column_width(&app)
        );
        bench_quit(&app);
    });
}

/// Every row the palette in `dialog` lists, those its list has not been handed yet too
/// (`palette::grow`).
fn palette_rows(dialog: &adw::Dialog) -> Option<gio::ListModel> {
    let list = find_widget(dialog.upcast_ref(), &|w| w.is::<gtk::ListView>());
    let selection = list.and_downcast::<gtk::ListView>()?.model();
    let slice = selection.and_downcast::<gtk::SingleSelection>()?.model();
    slice.and_downcast::<gtk::SliceListModel>()?.model()
}

/// The first rows the switcher shows for the query, and whether each is a file, a note a link
/// names that is not written yet, or a note found by an alias.
fn bench_switcher_rows(app: &Rc<App>) {
    let list = app.window.visible_dialog().and_then(|d| {
        find_widget(d.upcast_ref(), &|w| w.is::<gtk::ListView>()).and_downcast::<gtk::ListView>()
    });
    let Some(model) = list.and_then(|l| l.model()) else {
        return;
    };
    for i in 0..model.n_items().min(5) {
        let Some(boxed) = model.item(i).and_downcast::<glib::BoxedAnyObject>() else {
            continue;
        };
        match &**boxed.borrow::<Rc<crate::palette::Item>>() {
            crate::palette::Item::File(rel) => println!("bench switcher_row file {rel}"),
            crate::palette::Item::Missing(rel) => println!("bench switcher_row missing {rel}"),
            crate::palette::Item::Ignored(rel) => println!("bench switcher_row ignored {rel}"),
            crate::palette::Item::Alias { name, rel } => {
                println!("bench switcher_row alias {name} {rel}")
            }
            _ => {}
        }
    }
}

/// Find the first `GtkSearchEntry` for direct headless input. Pass the palette
/// dialog: searching from the window finds the sidebar entry first.
fn find_search_entry(w: &gtk::Widget) -> Option<gtk::SearchEntry> {
    if let Ok(e) = w.clone().downcast::<gtk::SearchEntry>() {
        return Some(e);
    }
    let mut child = w.first_child();
    while let Some(c) = child {
        if let Some(found) = find_search_entry(&c) {
            return Some(found);
        }
        child = c.next_sibling();
    }
    None
}

/// Read visible error-toast text through widgets because libadwaita has no
/// overlay query API.
fn bench_said(app: &Rc<App>) -> Option<String> {
    let label = find_widget(app.window.upcast_ref(), &|w| {
        w.downcast_ref::<gtk::Label>()
            .is_some_and(|l| l.label().starts_with("Cannot "))
    })?;
    Some(label.downcast::<gtk::Label>().ok()?.label().to_string())
}

/// The first widget in `root`'s subtree, `root` included, that `found` accepts.
fn find_widget(root: &gtk::Widget, found: &dyn Fn(&gtk::Widget) -> bool) -> Option<gtk::Widget> {
    if found(root) {
        return Some(root.clone());
    }
    let mut child = root.first_child();
    while let Some(c) = child {
        if let Some(hit) = find_widget(&c, found) {
            return Some(hit);
        }
        child = c.next_sibling();
    }
    None
}

/// Emit an entry-controller key press without a window manager or external input tool.
fn press_key(entry: &gtk::Entry, key: gdk::Key) {
    use glib::translate::IntoGlib;
    let controllers = entry.observe_controllers();
    for i in 0..controllers.n_items() {
        let Some(keys) = controllers
            .item(i)
            .and_downcast::<gtk::EventControllerKey>()
        else {
            continue;
        };
        keys.emit_by_name::<bool>(
            "key-pressed",
            &[&key.into_glib(), &0u32, &gdk::ModifierType::empty()],
        );
    }
}

/// Dispatch pending main-loop work so idle find highlighting reaches the buffer.
fn bench_pump() {
    let context = glib::MainContext::default();
    for _ in 0..10_000 {
        if !context.iteration(false) {
            return;
        }
    }
}

/// [`bench_pump`] for a drill that is a future: until the main loop has run what it has ready,
/// told by a low-priority idle, which runs once nothing above it is left. A pump there would poll
/// whichever other future is ready from inside this one, which glib refuses (`EnterError`).
async fn pumped() {
    let (done, idle) = futures_channel::oneshot::channel();
    let mut done = Some(done);
    glib::idle_add_local_full(glib::Priority::LOW, move || {
        if let Some(done) = done.take() {
            let _ = done.send(());
        }
        glib::ControlFlow::Break
    });
    let _ = idle.await;
}

/// What `ready` answers once it has an answer, asked every 50 ms for up to `ms`, past which
/// `bench <drill> timeout <what>` says what never came.
pub(crate) async fn until<R: Ready>(
    drill: &str,
    what: &str,
    ms: u64,
    ready: impl Fn() -> R,
) -> Option<R::Found> {
    until_every(drill, what, ms, 50, First::Look, ready).await
}

/// [`until`] asking every `every` ms, which a wait timing a paint or a race shortens, and with
/// [`First::Sleep`] only once the first interval has passed, for what holds until the change it
/// waits on has begun.
pub(crate) async fn until_every<R: Ready>(
    drill: &str,
    what: &str,
    ms: u64,
    every: u64,
    first: First,
    ready: impl Fn() -> R,
) -> Option<R::Found> {
    let (t, every) = (Instant::now(), Duration::from_millis(every));
    if first == First::Sleep {
        glib::timeout_future(every).await;
    }
    loop {
        if let Some(found) = ready().found() {
            return Some(found);
        }
        if t.elapsed() > Duration::from_millis(ms) {
            println!("bench {drill} timeout {what}");
            return None;
        }
        glib::timeout_future(every).await;
    }
}

/// Whether [`until_every`] asks before its first interval or after it.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum First {
    Look,
    Sleep,
}

/// What [`until`] waits on: an `Option` that turns `Some`, or a `bool` that turns true.
pub(crate) trait Ready {
    type Found;
    fn found(self) -> Option<Self::Found>;
}

impl Ready for bool {
    type Found = ();
    fn found(self) -> Option<()> {
        self.then_some(())
    }
}

impl<T> Ready for Option<T> {
    type Found = T;
    fn found(self) -> Option<T> {
        self
    }
}

/// The text tab `rel` opens in, once it is open, for up to `ms` ([`until`]).
pub(crate) async fn opened_tab(app: &Rc<App>, drill: &str, rel: &str, ms: u64) -> Option<Rc<Tab>> {
    app.open_path(rel);
    until(drill, &format!("tab {rel}"), ms, || app.tab_for(rel)).await
}

/// [`until`] for a drill with kernels running: past `ms`, say what the toasts said and quit, the
/// kernels stopped first, as a quit drops no vault and so stops nothing else.
pub(crate) async fn until_or_stop_kernels<T>(
    app: &Rc<App>,
    drill: &str,
    what: &str,
    ms: u64,
    ready: impl Fn() -> Option<T>,
) -> Option<T> {
    let found = until(drill, what, ms, ready).await;
    if found.is_none() {
        for said in app.toasts.shown() {
            println!("bench {drill} toast {said}");
        }
        for tab in app.notebooks() {
            app.stop_kernel(&tab);
        }
        glib::timeout_future(Duration::from_millis(2500)).await;
        bench_quit(app);
    }
    found
}

/// Until what `doc`'s server last published is about its text as it is
/// ([`crate::lang::Document::diagnosed`]), for ten seconds, past which
/// `bench <drill> timeout diagnostics <key>` says so. Code actions are asked with the diagnostics
/// last published, so a drill waits here after an edit before asking again.
async fn diagnosed(drill: &str, doc: &crate::lang::Document) {
    let what = format!("diagnostics {}", doc.key());
    until(drill, &what, 10_000, || doc.diagnosed()).await;
}

/// Exit 2 unless the vault is under `/tmp` (`make vault VAULT=/tmp/<name>`).
/// Typing drills autosave, so they must never use `testvault/` or real notes.
fn scratch_only(app: &Rc<App>, drill: &str) {
    let root = app.root();
    if !root.starts_with("/tmp") {
        eprintln!(
            "{drill} types into its note: run it on a scratch vault under /tmp, not {root:?}"
        );
        std::process::exit(2);
    }
}

/// Reject local vaults nested in another repository, preventing drill staging
/// from touching its index. Allow a vault that is its repository root or has
/// no repository yet. Remote git runs on the host and is not checked here.
fn own_repository_only(app: &Rc<App>, drill: &str) {
    if app.vault().is_none_or(|vault| vault.is_remote()) {
        return;
    }
    let root = app.root();
    let top = std::process::Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(&root)
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()));
    if let Some(top) = top.filter(|top| top.canonicalize().ok() != root.canonicalize().ok()) {
        eprintln!(
            "{drill} writes to the vault's repository: {root:?} is inside {top:?}; \
             run `git init` in it first, or use a vault outside any repository"
        );
        std::process::exit(2);
    }
}

/// Closing the window is not enough to end the process while a dialog is up: quit the
/// application so the bench always terminates.
fn bench_quit(app: &Rc<App>) {
    match app.window.application() {
        Some(gtk_app) => gtk_app.quit(),
        None => app.window.close(),
    }
}

fn ms_since(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1e3
}

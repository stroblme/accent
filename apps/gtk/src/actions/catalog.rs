/// Action names, labels and accelerators shared by menus and palette so commands
/// remain discoverable. AdwTabView owns positional tab navigation; MRU cycling is
/// implemented here because libadwaita does not track usage order.
pub const ACTIONS: &[(&str, &str, &[&str])] = &[
    ("win.pane-bibliography", "Bibliography Pane", &[]),
    ("win.bib-new", "New Bibliography…", &[]),
    ("win.bib-undo", "Undo Bibliography Edit", &[]),
    ("win.bib-redo", "Redo Bibliography Edit", &[]),
    ("win.bib-add", "Add Reference…", &[]),
    ("win.bib-open", "Open Bibliography", &[]),
    ("win.bib-edit", "Edit Reference…", &[]),
    ("win.bib-check", "Check Bibliography…", &[]),
    ("win.bib-merge", "Merge Duplicate References…", &[]),
    ("win.bib-refresh", "Refresh Reference Metadata…", &[]),
    ("win.bib-key", "Generate Citation Key…", &[]),
    ("win.bib-copy-keys", "Copy Citation Keys", &[]),
    ("win.bib-cite", "Insert Citation", &[]),
    ("win.bib-usages", "Find Citation Usages…", &[]),
    ("win.bib-pdf", "Open Attached PDF", &[]),
    ("win.bib-attach", "Attach PDF…", &[]),
    ("win.bib-download", "Download PDF…", &[]),
    ("win.bib-copy", "Copy to Bibliography…", &[]),
    ("win.bib-move", "Move to Bibliography…", &[]),
    ("win.bib-remove", "Remove References…", &[]),
    ("win.save", "Save", &["<Primary>s"]),
    ("win.save-as", "Save As…", &["<Primary><Shift>s"]),
    ("win.open-file", "Open File…", &["<Primary>o"]),
    ("win.new-file", "New File…", &["<Primary>n"]),
    ("win.new-folder", "New Folder…", &["<Primary><Shift>n"]),
    ("win.new-drawing", "New Drawing…", &[]),
    ("win.upload", "Upload Files…", &[]),
    ("win.add-folder", "Add Folder to Sidebar…", &[]),
    // No chords: `Ctrl+P`, the HIG's Print, is the palette (DESIGN.md, Deviations).
    ("win.print", "Print…", &[]),
    ("win.open-in-browser", "Open in Browser", &[]),
    ("win.export-pdf", "Export as PDF…", &[]),
    ("win.export-html", "Export as HTML…", &[]),
    ("win.export-png", "Export as PNG…", &[]),
    ("win.export-svg", "Export as SVG…", &[]),
    ("win.close-tab", "Close Tab", &["<Primary>w"]),
    ("win.close-pane-tabs", "Close Tabs in Pane", &[]),
    // Most-recently-used order, so one press is the note before this one. Both spellings of the
    // backwards chord, because X11 delivers Shift+Tab as `ISO_Left_Tab` and which of the two a
    // GTK trigger matches is a question of the keymap rather than of the table.
    ("win.next-tab", "Next Tab", &["<Primary>Tab"]),
    (
        "win.previous-tab",
        "Previous Tab",
        &["<Primary><Shift>Tab", "<Primary><Shift>ISO_Left_Tab"],
    ),
    ("win.terminal", "New Terminal", &["<Primary>j"]),
    ("win.terminal-remote", "New Remote Terminal…", &[]),
    // A shell here from a remote vault's window, where New Terminal opens one on the host.
    ("win.terminal-local", "New Local Terminal", &[]),
    // Actions rather than callbacks on the shell itself, so they rebind, list in the palette and
    // can be named by the terminal's own context menu. Both spellings carry Control and Shift, so
    // `forwarded` hands them back from a focused shell without being told to.
    (
        "win.terminal-copy",
        "Copy in Terminal",
        &["<Control><Shift>c"],
    ),
    (
        "win.terminal-paste",
        "Paste in Terminal",
        &["<Control><Shift>v"],
    ),
    ("win.terminal-share", "Share with MCP", &[]),
    ("win.terminal-revoke", "Revoke MCP Access", &[]),
    // A paste that never makes a link of a URL over a selection nor Markdown of formatted text.
    // Unbound: `Ctrl+Shift+V` is Paste in Terminal's chord, which a text tab, a notebook or a
    // diagram in front answers with this.
    ("win.paste-plain", "Paste as Plain Text", &[]),
    // Split Right takes VS Code's chord; the other three are menu and palette only, because
    // three more accelerators for the same idea is three more chords nobody has to spare.
    ("win.split-right", "Split Right", &["<Primary>backslash"]),
    ("win.split-left", "Split Left", &[]),
    ("win.split-up", "Split Up", &[]),
    ("win.split-down", "Split Down", &[]),
    // Move the tab into the pane that way, splitting one off only when there is none. Left and
    // right alone carry chords: `Shift+Alt+Up` / `Shift+Alt+Down` are the multi-caret pair, and
    // every plainer arrow chord is spoken for — `Alt+Left` / `Alt+Right` are Back and Forward,
    // and `Alt+Up` / `Alt+Down` and `Ctrl+Alt`+arrow are on DESIGN.md's never-bind list.
    ("win.move-tab-left", "Move Tab Left", &["<Shift><Alt>Left"]),
    (
        "win.move-tab-right",
        "Move Tab Right",
        &["<Shift><Alt>Right"],
    ),
    ("win.move-tab-up", "Move Tab Up", &[]),
    ("win.move-tab-down", "Move Tab Down", &[]),
    // Out of the window altogether, into one of its own with no vault (`Shell::move_apart`).
    ("win.move-to-new-window", "Move to New Window", &[]),
    // Held at the start of its pane's bar, keeping its title and its close button. Two actions
    // rather than one toggle, so the menu names what it will do and the label still comes from
    // this table.
    ("win.pin-tab", "Pin Tab", &[]),
    ("win.unpin-tab", "Unpin Tab", &[]),
    // The divider of the nearest split around the active pane that runs that way, one step of a
    // grid anchored at the centre (`panes::divider_step`). No chord (user decision 2026-10-13):
    // the obvious four, `Ctrl+Alt`+arrows, are GNOME's workspace switching, which a stock desktop
    // takes before the window sees them; the palette runs them, and `[shortcuts]` binds them.
    ("win.divider-left", "Move Divider Left", &[]),
    ("win.divider-right", "Move Divider Right", &[]),
    ("win.divider-up", "Move Divider Up", &[]),
    ("win.divider-down", "Move Divider Down", &[]),
    ("app.new-window", "New Window", &[]),
    ("app.open-local", "Open Local…", &["<Primary><Shift>o"]),
    ("app.open-remote", "Open Remote…", &[]),
    ("win.open-recent", "Open Recent…", &["<Primary>r"]),
    ("app.close-vault", "Close Vault", &[]),
    ("win.reload-window", "Reload Window", &[]),
    // Save's session half, for the primary menu of a window of shells: a focused shell keeps
    // `Ctrl+S`, and Save over a note in front saves the note.
    ("win.save-session", "Save Session…", &[]),
    ("win.close-session", "Close Session", &[]),
    ("app.quit", "Quit", &["<Primary>q"]),
    ("win.palette-files", "Go to File…", &["<Primary>e"]),
    (
        "win.palette-commands",
        "Run a Command…",
        &["<Primary>p", "<Primary><Shift>p"],
    ),
    // The palette's `@` and `#` modes, for a reader who would rather bind them than type them.
    ("win.palette-symbols", "Go to Symbol…", &[]),
    ("win.palette-tags", "Filter by Tag…", &[]),
    ("win.find", "Find", &["<Primary>f"]),
    ("win.replace", "Replace", &["<Primary>h"]),
    (
        "win.replace-in-files",
        "Replace in Files",
        &["<Primary><Shift>h"],
    ),
    ("win.find-next", "Find Next", &["F3"]),
    ("win.find-previous", "Find Previous", &["<Shift>F3"]),
    ("win.goto-line", "Go to Line", &["<Primary>g"]),
    ("win.duplicate-line", "Duplicate Line", &["<Primary>d"]),
    ("win.delete-line", "Delete Line", &["<Primary>l"]),
    (
        "win.newline-below",
        "Insert Line Below",
        &["<Primary>Return"],
    ),
    ("win.toggle-comment", "Toggle Comment", &["<Primary>k"]),
    // Notes only. `Ctrl+L` is Delete Line, `Ctrl+Shift+L` Select All Occurrences.
    ("win.toggle-task", "Toggle Task", &["<Alt>x"]),
    ("win.toggle-wrap", "Toggle Word Wrap", &["<Alt>z"]),
    ("win.scroll-up", "Scroll Up", &["<Primary>Up"]),
    ("win.scroll-down", "Scroll Down", &["<Primary>Down"]),
    ("win.caret-above", "Add Caret Above", &["<Shift><Alt>Up"]),
    ("win.caret-below", "Add Caret Below", &["<Shift><Alt>Down"]),
    // JetBrains' chord: `Ctrl+D`, VS Code's, is Duplicate Line here.
    (
        "win.next-occurrence",
        "Add Caret at Next Occurrence",
        &["<Alt>j"],
    ),
    // VS Code's chord, which moved Outline Pane to `Ctrl+Shift+W`.
    (
        "win.all-occurrences",
        "Select All Occurrences",
        &["<Primary><Shift>l"],
    ),
    (
        "win.zoom-in",
        "Zoom In",
        &["<Primary>plus", "<Primary>equal", "<Primary>KP_Add"],
    ),
    (
        "win.zoom-out",
        "Zoom Out",
        &["<Primary>minus", "<Primary>KP_Subtract"],
    ),
    (
        "win.zoom-reset",
        "Reset Zoom",
        &["<Primary>0", "<Primary>KP_0"],
    ),
    ("win.sidebar", "Toggle Sidebar", &["F9"]),
    ("win.pane-files", "Files Pane", &["<Primary><Shift>e"]),
    ("win.pane-search", "Search Pane", &["<Primary><Shift>f"]),
    // No chord: it is the Search pane's own All button, and the palette is how a command with
    // no chord is found.
    ("win.search-all", "Search Ignored Files", &[]),
    ("win.pane-info", "Info Pane", &["<Primary><Shift>b"]),
    // No chord: the Info pane's own section, found by name.
    ("win.file-details", "Show File Details", &[]),
    ("win.pane-git", "Git Pane", &["<Primary><Shift>g"]),
    ("win.git-sync", "Sync", &[]),
    ("win.git-sync-all", "Sync All Repositories", &[]),
    ("win.git-merge", "Merge Branch…", &[]),
    ("win.git-merge-abort", "Abort Merge", &[]),
    ("win.git-delete-branch", "Delete Branch…", &[]),
    // The palette's alone: a vault without a repository has no Git pane to put a button in.
    ("win.git-init", "Initialize Git Repository", &[]),
    // The conflict block holding the caret (`conflict.rs`), unbound as VS Code leaves them: the
    // buttons over each block are the pointer's way.
    ("win.conflict-current", "Accept Current Change", &[]),
    ("win.conflict-incoming", "Accept Incoming Change", &[]),
    ("win.conflict-both", "Accept Both Changes", &[]),
    (
        "win.conflict-all-current",
        "Accept All Current Changes",
        &[],
    ),
    (
        "win.conflict-all-incoming",
        "Accept All Incoming Changes",
        &[],
    ),
    ("win.merge-resolved", "Mark Resolved", &[]),
    // The hunk holding the caret in a comparison, as unbound: the buttons on each hunk's band
    // are the pointer's way.
    ("win.hunk-stage", "Stage Hunk", &[]),
    ("win.hunk-revert", "Revert Hunk", &[]),
    ("win.hunk-take", "Take Hunk", &[]),
    ("win.hunk-both", "Keep Both Versions", &[]),
    // The toggle a commit's file has at the end of its title row, as unbound.
    ("win.diff-show-changes", "Show Changes", &[]),
    // A diagram's comparison: its drawing, the changes marked on it and its old version, as
    // unbound, `n`, `p` and `o` on the canvas being the keys.
    ("win.diff-show-drawing", "Show Drawing", &[]),
    ("win.diff-next-change", "Next Change", &[]),
    ("win.diff-previous-change", "Previous Change", &[]),
    ("win.diff-show-old", "Show Old Version", &[]),
    ("win.conflict-next", "Next Conflict", &[]),
    ("win.conflict-previous", "Previous Conflict", &[]),
    ("win.pane-outline", "Outline Pane", &["<Primary><Shift>w"]),
    (
        "win.pane-properties",
        "Properties Pane",
        &["<Primary><Shift>a"],
    ),
    // Back and forward walk the active pane's history, over every kind of document. They take
    // the chords a browser uses for the same idea, and the mouse's side buttons with them.
    ("win.back", "Back", &["<Alt>Left"]),
    ("win.forward", "Forward", &["<Alt>Right"]),
    // The PDF reader. The rest live in the palette, found by name rather than by chord.
    //
    // Paging carries no chord here, and cannot: a reader pages with `Space`, `Shift+Space`, `n`,
    // `p` and the arrows, and an application accelerator is dispatched at the window ahead of
    // whatever has the keyboard — a bare `space` in this table would stop the editor, the
    // terminal and every entry in the app from taking one. Those keys stay on the PDF tab's own
    // controller (`PdfTab::wire_keys`), which fires these two actions rather than paging itself,
    // so the palette lists the commands and anything that can activate an action can page.
    ("win.pdf-next-page", "Next Page", &[]),
    ("win.pdf-previous-page", "Previous Page", &[]),
    ("win.pdf-fit-width", "Fit Width", &[]),
    ("win.pdf-fit-page", "Fit Height", &[]),
    ("win.pdf-invert", "Invert PDF Colours", &[]),
    ("win.image-invert", "Invert Image Colours", &[]),
    ("win.image-copy", "Copy Image", &[]),
    ("win.pdf-copy", "Copy Selection", &[]),
    // The Select tool's, which the PDF tab's key controller fires on `Ctrl+X`, `Ctrl+V`, `Ctrl+D`,
    // `Delete` and `Ctrl+A`, carrying none here for the paging commands' reason.
    ("win.pdf-cut", "Cut Selection", &[]),
    ("win.pdf-paste", "Paste into PDF", &[]),
    // A picture file chosen, landing as a pasted one does.
    ("win.pdf-insert-picture", "Insert Picture…", &[]),
    ("win.pdf-duplicate", "Duplicate Selection", &[]),
    ("win.pdf-delete", "Delete Selection", &[]),
    ("win.pdf-select-all", "Select All Drawings", &[]),
    // The ring's Colour swatches by the names their tooltips give them, offered while Select holds
    // something a recolour reaches (`App::sync_recolour`).
    (
        "win.pdf-recolour-1",
        "Recolour Selection: Accent Colour",
        &[],
    ),
    ("win.pdf-recolour-2", "Recolour Selection: Colour 2", &[]),
    ("win.pdf-recolour-3", "Recolour Selection: Colour 3", &[]),
    ("win.pdf-recolour-4", "Recolour Selection: Colour 4", &[]),
    ("win.pdf-recolour-5", "Recolour Selection: Colour 5", &[]),
    ("win.pdf-recolour-6", "Recolour Selection: Black", &[]),
    // No accelerator here for the same reason the paging commands have none: `Ctrl+Z` over a
    // note is GtkSourceView's own undo, and an application accelerator would take it from every
    // text view in the window. The PDF tab's key controller fires these two.
    ("win.pdf-undo", "Undo PDF Edit", &[]),
    ("win.pdf-redo", "Redo PDF Edit", &[]),
    ("win.pdf-copy-link", "Copy Link to Selection", &[]),
    ("win.pdf-export-highlights", "Export Highlights to PDF", &[]),
    // A form's fields back to their defaults, as its own Reset button would (DESIGN.md, PDF Forms).
    ("win.pdf-reset-form", "Reset Form", &[]),
    // SyncTeX, both ways between a LaTeX build's PDF and its sources (`synctex.rs`); Ctrl+click
    // on a page is Go to Source too, as in every LaTeX viewer.
    ("win.pdf-go-to-source", "Go to Source", &[]),
    ("win.show-in-pdf", "Show in PDF", &[]),
    ("win.pdf-draw", "Drawing", &["<Primary><Shift>i"]),
    ("win.pdf-pen", "Pen", &[]),
    ("win.pdf-highlighter", "Highlighter", &[]),
    ("win.pdf-eraser", "Eraser", &[]),
    ("win.pdf-line", "Line", &[]),
    ("win.pdf-rect", "Rectangle", &[]),
    ("win.pdf-circle", "Circle", &[]),
    ("win.pdf-text", "Text", &[]),
    ("win.pdf-select", "Select", &[]),
    ("win.insert-sketch", "Insert Sketch", &[]),
    // A page put in before or after, taken out, or moved from the one being read. The thumbnail
    // strip does the same by pointer, on any page.
    ("win.pdf-add-page-before", "Add Page Before", &[]),
    ("win.pdf-add-page-after", "Add Page After", &[]),
    ("win.pdf-delete-page", "Delete Page", &[]),
    ("win.pdf-move-page-up", "Move Page Up", &[]),
    ("win.pdf-move-page-down", "Move Page Down", &[]),
    // The diagram tab. Undo, Redo, Delete Selection, Select All Shapes, Edit Label and the
    // paging commands are the canvas's own keys, which fire these, and carry no chord for the
    // PDF's reason: `Ctrl+Z`, `Ctrl+A`, `Delete` and `Return` belong to whatever has the
    // keyboard. Duplicate Selection is `Ctrl+D`, which is Duplicate Line's chord, and Group is
    // `Ctrl+G`, Go to Line's, which `run_action` hands to a diagram in front.
    ("win.diagram-undo", "Undo Diagram Edit", &[]),
    ("win.diagram-redo", "Redo Diagram Edit", &[]),
    ("win.diagram-delete", "Delete Selection", &[]),
    ("win.diagram-delete-all", "Delete with Edges", &[]),
    ("win.diagram-duplicate", "Duplicate Selection", &[]),
    ("win.diagram-cut", "Cut", &[]),
    ("win.diagram-copy", "Copy", &[]),
    ("win.diagram-paste", "Paste into Diagram", &[]),
    // The one shape's position and size and the one cell's style, as the Properties pane's
    // Position, Size and Style groups copy them, and pasted onto the selection.
    ("win.diagram-copy-position", "Copy Position", &[]),
    ("win.diagram-paste-position", "Paste Position", &[]),
    ("win.diagram-copy-size", "Copy Size", &[]),
    ("win.diagram-paste-size", "Paste Size", &[]),
    ("win.diagram-copy-style", "Copy Style", &[]),
    ("win.diagram-paste-style", "Paste Style", &[]),
    // The ring's swatches by the names their tooltips give them, each recolouring the selection
    // as its click does.
    (
        "win.diagram-recolour-1",
        "Recolour Selection: Swatch 1",
        &[],
    ),
    (
        "win.diagram-recolour-2",
        "Recolour Selection: Swatch 2",
        &[],
    ),
    (
        "win.diagram-recolour-3",
        "Recolour Selection: Swatch 3",
        &[],
    ),
    (
        "win.diagram-recolour-4",
        "Recolour Selection: Swatch 4",
        &[],
    ),
    (
        "win.diagram-recolour-5",
        "Recolour Selection: Swatch 5",
        &[],
    ),
    (
        "win.diagram-recolour-6",
        "Recolour Selection: Swatch 6",
        &[],
    ),
    ("win.diagram-group", "Group", &[]),
    ("win.diagram-ungroup", "Ungroup", &[]),
    ("win.diagram-select-all", "Select All Shapes", &[]),
    ("win.diagram-edit-label", "Edit Label", &[]),
    ("win.diagram-clear-waypoints", "Clear Waypoints", &[]),
    // draw.io's Turn for arrows, `Ctrl+R`, which is Open Recent's chord here.
    ("win.diagram-reverse", "Reverse Arrow", &[]),
    ("win.diagram-next-page", "Next Diagram Page", &[]),
    ("win.diagram-previous-page", "Previous Diagram Page", &[]),
    ("win.diagram-go-to-page", "Go to Diagram Page…", &[]),
    ("win.diagram-fit-width", "Fit Width", &[]),
    ("win.diagram-fit-height", "Fit Height", &[]),
    ("win.diagram-add-page", "Add Diagram Page", &[]),
    (
        "win.diagram-add-page-before",
        "Add Diagram Page Before",
        &[],
    ),
    ("win.diagram-add-page-after", "Add Diagram Page After", &[]),
    ("win.diagram-rename-page", "Rename Diagram Page…", &[]),
    ("win.diagram-delete-page", "Delete Diagram Page", &[]),
    ("win.diagram-move-page-up", "Move Diagram Page Up", &[]),
    ("win.diagram-move-page-down", "Move Diagram Page Down", &[]),
    ("win.diagram-to-front", "Bring to Front", &[]),
    ("win.diagram-forward", "Bring Forward", &[]),
    ("win.diagram-backward", "Send Backward", &[]),
    ("win.diagram-to-back", "Send to Back", &[]),
    ("win.diagram-invert", "Invert Diagram Colours", &[]),
    ("win.diagram-grid", "Show Grid", &[]),
    ("win.diagram-select", "Select and Move", &[]),
    ("win.diagram-rect", "Add Rectangle", &[]),
    ("win.diagram-ellipse", "Add Ellipse", &[]),
    ("win.diagram-shape", "Add Shape", &[]),
    ("win.diagram-text", "Add Text", &[]),
    ("win.diagram-connector", "Add Connector", &[]),
    ("win.diagram-image", "Add Image…", &[]),
    // The notebook tab. Undo and Redo are its own keys, as a diagram's canvas's are, and carry no
    // chord for the same reason; so are the cell chords (`notebook::own_key`), which a cell's
    // editor would take first. The cell commands act on the selected cell, and its buttons and
    // its More menu are the pointer's way to them.
    ("win.notebook-undo", "Undo Notebook Edit", &[]),
    ("win.notebook-redo", "Redo Notebook Edit", &[]),
    ("win.notebook-insert-above", "Insert Cell Above", &[]),
    ("win.notebook-insert-below", "Insert Cell Below", &[]),
    (
        "win.notebook-insert-markdown",
        "Insert Markdown Cell Below",
        &[],
    ),
    ("win.notebook-delete-cell", "Delete Cell", &[]),
    ("win.notebook-move-up", "Move Cell Up", &[]),
    ("win.notebook-move-down", "Move Cell Down", &[]),
    ("win.notebook-to-code", "Change Cell to Code", &[]),
    ("win.notebook-to-markdown", "Change Cell to Markdown", &[]),
    ("win.notebook-to-raw", "Change Cell to Raw", &[]),
    ("win.notebook-split", "Split Cell", &[]),
    ("win.notebook-join", "Join with Next Cell", &[]),
    // A notebook's kernel (`notebook::kernel`): Run Cell answers Insert Line Below's chord in a
    // notebook, and Run Cell and Advance is its own key.
    ("win.notebook-run-cell", "Run Cell", &[]),
    ("win.notebook-run-advance", "Run Cell and Advance", &[]),
    ("win.notebook-run-all", "Run All", &[]),
    ("win.notebook-interrupt", "Interrupt Kernel", &[]),
    // Start Debugging's `Ctrl+F5` does it while a notebook is in front.
    ("win.notebook-debug-cell", "Debug Cell", &[]),
    ("win.notebook-restart", "Restart Kernel", &[]),
    ("win.notebook-shut-down", "Shut Down Kernel", &[]),
    ("win.notebook-clear-outputs", "Clear Outputs", &[]),
    ("win.notebook-clear-all-outputs", "Clear All Outputs", &[]),
    ("win.open-as-text", "Open as Text", &[]),
    ("win.open-as-image", "Open as Image", &[]),
    ("win.open-as-diagram", "Open as Diagram", &[]),
    ("win.open-as-notebook", "Open as Notebook", &[]),
    ("win.open-in-accent", "Open in Accent's Editor", &[]),
    ("win.python-environment", "Select Python Environment", &[]),
    ("win.view-mode", "Toggle Preview", &["<Primary>m"]),
    ("win.minimap", "Toggle Minimap", &[]),
    ("win.graph", "Show Graph", &["<Primary><Shift>m"]),
    ("win.graph-all", "Show Whole Vault", &[]),
    ("win.graph-unresolved", "Show Unresolved Links", &[]),
    ("win.graph-tags", "Show Tags", &[]),
    ("win.graph-images", "Show Images", &[]),
    ("win.graph-orphans", "Show Orphans", &[]),
    ("win.graph-arrows", "Show Arrows", &[]),
    ("win.graph-reset", "Reset Graph", &[]),
    // No chord: `Ctrl+H`, the file managers' own, is Replace here.
    ("win.show-hidden-files", "Show Hidden Files", &[]),
    ("win.sort-files-menu", "Sort Files…", &[]),
    ("win.copy-name", "Copy Name", &[]),
    ("win.copy-relative-path", "Copy Relative Path", &[]),
    ("win.copy-absolute-path", "Copy Absolute Path", &[]),
    ("win.show-in-files", "Show in Files", &[]),
    ("win.reveal-in-sidebar", "Reveal in Sidebar", &[]),
    (
        "win.follow-link",
        "Go to Definition",
        &["<Primary><Shift>Return", "F12"],
    ),
    // `Ctrl+.`, VS Code's, is GtkTextView's emoji chooser (user decision 2026-10-22).
    ("win.quick-fix", "Quick Fix…", &["<Alt>Return"]),
    ("win.source-action", "Source Action…", &[]),
    // GTK reports Shift+[ and Shift+] as brace keysyms on a US keyboard.
    ("win.fold", "Fold", &["<Primary>braceleft"]),
    ("win.unfold", "Unfold", &["<Primary>braceright"]),
    ("win.fold-all", "Fold All", &[]),
    ("win.unfold-all", "Unfold All", &[]),
    (
        "win.lsp-restart-file",
        "Restart File in Language Server",
        &[],
    ),
    // VS Code's F9 is the sidebar's here.
    (
        "win.debug-toggle-breakpoint",
        "Toggle Breakpoint",
        &["<Primary>F9"],
    ),
    (
        "win.debug-remove-breakpoints",
        "Remove All Breakpoints",
        &[],
    ),
    ("win.debug-watch", "Add to Watch", &[]),
    // VS Code's F5 is Presentation Mode's outside a session here.
    ("win.debug-start", "Start Debugging", &["<Primary>F5"]),
    ("win.debug-run", "Run Without Debugging", &[]),
    // Enabled as the session's state allows (`App::sync_debug`), so the Code pane's strip greys
    // what cannot be done now and the palette's entries do nothing. VS Code's keys, heard only
    // while a session runs ([`SESSION`]).
    ("win.debug-continue", "Continue", &["F5"]),
    ("win.debug-pause", "Pause", &["F6"]),
    ("win.debug-step-over", "Step Over", &["F10"]),
    ("win.debug-step-into", "Step Into", &["F11"]),
    ("win.debug-step-out", "Step Out", &["<Shift>F11"]),
    (
        "win.debug-restart",
        "Restart Debugging",
        &["<Primary><Shift>F5"],
    ),
    ("win.debug-stop", "Stop Debugging", &["<Shift>F5"]),
    ("win.debug-console", "Debug Console", &[]),
    ("win.rename", "Rename…", &["F2"]),
    // No chord: Delete over a tree row already trashes, from the tree's own key controller, and
    // a chord that reaches a focused editor is the last thing a delete should have.
    ("win.trash", "Move to Trash", &[]),
    // A remote vault has no trash, so there the same command deletes, asking first.
    ("win.delete", "Delete…", &[]),
    // The Files tree's own commands, for the selected row or the tab in front. Each names what it
    // acts on, which its menu item leaves to the row it is opened on.
    ("win.open-in-new-window", "Open in New Window", &[]),
    ("win.open-in-terminal", "Open Folder in Terminal", &[]),
    ("win.cut-file", "Cut File", &[]),
    ("win.copy-file", "Copy File", &[]),
    ("win.move-file-to", "Move File to…", &[]),
    ("win.paste-files", "Paste Files", &[]),
    ("win.download-file", "Download File…", &[]),
    ("win.exclude-folder", "Leave Folder Out of Search", &[]),
    ("win.reload-folder", "Reload Folder", &[]),
    (
        "win.new-from-template",
        "New from Template…",
        &["<Primary><Shift>d"],
    ),
    ("win.insert-template", "Insert Template…", &[]),
    ("win.present", "Presentation Mode", &["F5"]),
    // Presentation's own `L`, heard by the window while presenting (`wire::wire_window`): a bare
    // letter in the table would be taken from every entry.
    ("win.laser", "Laser Pointer", &[]),
    ("win.fullscreen", "Fullscreen", &["F11"]),
    ("win.preferences", "Preferences", &["<Primary>comma"]),
    // GNOME's chord for it (`Ctrl+?`); `F1`, help, is on the never-bind list.
    (
        "win.shortcuts",
        "Keyboard Shortcuts",
        &["<Primary>question"],
    ),
    ("win.menu", "Primary Menu", &["F10"]),
    ("win.about", "About accent", &[]),
];

#[cfg(test)]
mod tests {
    use super::super::*;

    #[test]
    fn accels_for_prefers_the_override() {
        let mut config = Config::default();
        assert_eq!(accels_for(&config, "win.save"), ["<Primary>s"]);
        assert!(accels_for(&config, "win.about").is_empty());
        assert!(accels_for(&config, "win.nonexistent").is_empty());

        config.shortcuts.insert(
            "win.save".to_string(),
            vec!["<Control><Shift>s".to_string()],
        );
        // An override replaces the whole list rather than adding to it.
        assert_eq!(accels_for(&config, "win.save"), ["<Control><Shift>s"]);
        // An empty override is "unbound", not "fall back to the default".
        config.shortcuts.insert("win.find".to_string(), Vec::new());
        assert!(accels_for(&config, "win.find").is_empty());
    }

    /// `Ctrl+Alt` with anything is GNOME's (workspace switching, the never-bind list), which a stock
    /// desktop takes before the window sees it: no default may need it rebound to arrive.
    #[test]
    fn no_default_chord_is_the_desktops() {
        for (action, _, accels) in ACTIONS {
            for accel in *accels {
                assert!(
                    !(accel.contains("<Control>") && accel.contains("<Alt>")),
                    "{action} defaults to {accel}"
                );
            }
        }
    }

    /// A misspelt name in [`EDITING`] would leave that chord bound everywhere.
    #[test]
    fn editing_actions_are_in_the_action_table() {
        for action in EDITING {
            assert!(
                ACTIONS.iter().any(|(name, _, _)| name == action),
                "{action} is an editing chord but not in ACTIONS"
            );
        }
    }

    /// Every action the capture controllers claim has to be in the table they read their chords
    /// from, or a rebind would silently drop it; a session's too, and those it shadows.
    #[test]
    fn captured_actions_are_in_the_action_table() {
        for action in CAPTURED.iter().chain(SESSION).chain(SHADOWED) {
            assert!(
                ACTIONS.iter().any(|(name, _, _)| name == action),
                "{action} is captured but not in ACTIONS"
            );
        }
    }

    /// The tab menu builds its action names with `format!`, so nothing but this says that what it
    /// puts on a menu is a command the window has and the palette lists.
    #[test]
    fn the_tab_menu_names_actions_that_exist() {
        let loose = TabMenu {
            movable: true,
            view: Some("win.open-in-accent"),
            file: TabFile::Loose(Some(Kind::Diagram), false),
            ..TabMenu::default()
        };
        let pinned = TabMenu {
            pinned: true,
            view: Some("win.open-as-text"),
            ..TabMenu::default()
        };
        for tab in [loose, pinned] {
            let menu = gio::Menu::new();
            fill_tab_menu(&menu, &tab);
            for action in menu_actions(menu.upcast_ref()) {
                assert!(
                    ACTIONS.iter().any(|(name, _, _)| *name == action),
                    "{action} is on the tab menu but not in ACTIONS"
                );
            }
        }
    }

    /// Split ▸ and Move Tab ▸ lead, each side an item, then Move to New Window on a tab another
    /// window can open (not a shell, a comparison or a remote vault's file) and the pin.
    #[test]
    fn the_tab_menu_leads_with_its_moves() {
        let head = |movable, pinned| {
            let menu = gio::Menu::new();
            fill_tab_menu(
                &menu,
                &TabMenu {
                    movable,
                    pinned,
                    ..TabMenu::default()
                },
            );
            let section = menu.item_link(0, "section").expect("the tab's section");
            crate::fileops::labels(&section)
        };
        assert_eq!(
            head(true, false),
            ["Split", "Move Tab", "Move to New Window", "Pin Tab"]
        );
        assert_eq!(head(false, true), ["Split", "Move Tab", "Unpin Tab"]);
        let menu = gio::Menu::new();
        fill_tab_menu(&menu, &TabMenu::default());
        let actions = menu_actions(menu.upcast_ref());
        assert_eq!(
            actions[..4],
            [
                "win.split-left",
                "win.split-right",
                "win.split-up",
                "win.split-down"
            ]
        );
        // A shell or a comparison has nothing more, and a pane starts with that menu.
        assert_eq!(menu.n_items(), 1);
        assert_eq!(tab_menu().n_items(), 1);
    }

    /// A vault file's tab has the tree's file part through the window's `fileops` actions, a loose
    /// file only what names, shows and prints it.
    #[test]
    fn the_tab_menu_names_its_file_as_the_tree_does() {
        let actions = |file| {
            let menu = gio::Menu::new();
            fill_tab_menu(
                &menu,
                &TabMenu {
                    file,
                    ..TabMenu::default()
                },
            );
            menu_actions(menu.upcast_ref())[9..].to_vec()
        };
        let facts = crate::fileops::Facts {
            at: crate::fileops::At::Tab,
            prints: Some(Kind::Pdf),
            ..Default::default()
        };
        let vault = actions(TabFile::Vault {
            rel: "a.pdf".into(),
            facts,
        });
        assert_eq!(vault.first().map(String::as_str), Some("fileops.rename"));
        assert_eq!(vault.last().map(String::as_str), Some("fileops.trash"));
        assert!(vault.iter().any(|a| a == "fileops.reveal"));
        assert!(vault.iter().any(|a| a == "fileops.export-pdf"));
        assert_eq!(
            actions(TabFile::Loose(Some(Kind::Note), false)),
            [
                "win.copy-name",
                "win.copy-absolute-path",
                "win.show-in-files",
                "win.print",
                "win.export-pdf",
                "win.export-html"
            ]
        );
    }

    /// Print… and the exports are on every file's menu, not the window's.
    #[test]
    fn no_primary_menu_prints() {
        use crate::shell::{Loose, WindowKey};
        for key in [
            WindowKey::Vault("/home/me/Notes".into()),
            WindowKey::Loose(Loose::Documents),
            WindowKey::Loose(Loose::Terminal),
            WindowKey::Terminal("terminal://dev".into()),
        ] {
            let actions = menu_actions(primary_menu(&key).upcast_ref());
            assert!(!actions.iter().any(|a| PRINTS.contains(&a.as_str())));
        }
    }

    /// Every action a menu names, its sections' and submenus' included, in the order it shows
    /// them.
    fn menu_actions(menu: &gio::MenuModel) -> Vec<String> {
        (0..menu.n_items())
            .flat_map(
                |i| match (menu.item_link(i, "section")).or(menu.item_link(i, "submenu")) {
                    Some(section) => menu_actions(&section),
                    None => menu
                        .item_attribute_value(i, "action", None)
                        .and_then(|action| action.get::<String>())
                        .into_iter()
                        .collect(),
                },
            )
            .collect()
    }

    #[test]
    fn the_primary_menu_offers_only_what_the_window_can_do() {
        use crate::shell::{Loose, WindowKey};
        let vault = primary_actions(&WindowKey::Vault("/home/me/Notes".into()));
        // Save acts on the tab in front, so it is not here.
        assert_eq!(
            vault[0],
            ["win.new-file", "win.new-folder", "win.open-file"]
        );
        assert_eq!(
            vault[1],
            [
                "app.open-local",
                "app.open-remote",
                "win.open-recent",
                "win.reload-window",
                "app.close-vault"
            ]
        );
        // Without a vault there is nothing to make a file in and no vault to close. A window of
        // shells saves its session, named or not, and a named session is closed as one.
        let named = primary_actions(&WindowKey::Terminal("terminal://dev".into()));
        let unnamed = primary_actions(&WindowKey::Loose(Loose::Terminal));
        for menu in [&named, &unnamed] {
            assert_eq!(menu[0], ["win.open-file"]);
            assert_eq!(menu[2..], vault[2..]);
        }
        assert_eq!(
            named[1],
            [
                "app.open-local",
                "app.open-remote",
                "win.open-recent",
                "win.reload-window",
                "win.save-session",
                "win.close-session"
            ]
        );
        assert_eq!(
            unnamed[1],
            [
                "app.open-local",
                "app.open-remote",
                "win.open-recent",
                "win.reload-window",
                "win.save-session"
            ]
        );
        let documents = primary_actions(&WindowKey::Loose(Loose::Documents));
        assert_eq!(documents[0], ["win.open-file"]);
        assert_eq!(
            documents[1],
            [
                "app.open-local",
                "app.open-remote",
                "win.open-recent",
                "win.reload-window"
            ]
        );
        // New Terminal in a remote vault's window opens a shell on the host, so there a shell on
        // this machine is an item of its own.
        let remote = primary_actions(&WindowKey::Vault("ssh://box/srv/vault".into()));
        // Find and Toggle Preview act on the document, not the window.
        assert_eq!(
            vault[2],
            ["win.terminal", "win.terminal-remote", "win.present"]
        );
        assert_eq!(
            remote[2],
            [
                "win.terminal",
                "win.terminal-remote",
                "win.terminal-local",
                "win.present"
            ]
        );
        // Every item is a command the window has, which is where its label comes from.
        for menu in [vault, documents, remote, named, unnamed] {
            for action in menu.iter().flatten() {
                assert!(
                    ACTIONS.iter().any(|(name, _, _)| name == action),
                    "{action}"
                );
            }
        }
        assert!(
            ACTIONS
                .iter()
                .any(|(name, _, _)| *name == "win.close-session")
        );
    }

    /// Same guard for the mouse: a side button fires an action by name, so the name has to be one
    /// the window actually has.
    #[test]
    fn the_side_buttons_name_actions_that_exist() {
        assert_eq!(nav_action(8), Some("win.back"));
        assert_eq!(nav_action(9), Some("win.forward"));
        // The three GTK does name are everyone else's: click, paste, context menu.
        for button in [1, 2, 3] {
            assert_eq!(nav_action(button), None);
        }
        for action in [8, 9].into_iter().filter_map(nav_action) {
            assert!(
                ACTIONS.iter().any(|(name, _, _)| *name == action),
                "{action} is on a mouse button but not in ACTIONS"
            );
        }
    }

    /// The reserved set is what a focused shell does not get, and it is pure data: everything
    /// else in the table is unbound for as long as a terminal has the keyboard.
    #[test]
    fn a_focused_shell_keeps_everything_but_the_reserved_set() {
        // Kept: closing a tab, opening a shell, scaling one, leaving fullscreen, and every
        // Ctrl+Shift chord in the table — Copy and Paste in Terminal among them.
        assert!(reserved("win.close-tab", "<Primary>w"));
        assert!(reserved("win.terminal", "<Primary>j"));
        assert!(reserved("win.fullscreen", "F11"));
        assert!(reserved("win.new-folder", "<Primary><Shift>n"));
        assert!(reserved("win.terminal-copy", "<Control><Shift>c"));
        assert!(reserved("win.terminal-paste", "<Control><Shift>v"));
        // Moving a tab has to mean the same thing over every tab, terminals included, and
        // `Shift+Alt`+arrow has no readline meaning to cost a shell.
        assert!(reserved("win.move-tab-left", "<Shift><Alt>Left"));
        assert!(reserved("win.move-tab-right", "<Shift><Alt>Right"));
        // So does moving a divider, which is the pane's and not the tab's.
        assert!(reserved("win.divider-left", "<Primary><Alt>Left"));
        assert!(reserved("win.divider-down", "<Primary><Alt>Down"));
        // Every spelling of the zoom chords, or Ctrl+= would zoom the shell while Ctrl+plus went
        // to readline.
        for accel in ["<Primary>plus", "<Primary>equal", "<Primary>KP_Add"] {
            assert!(reserved("win.zoom-in", accel));
        }
        assert!(reserved("win.zoom-out", "<Primary>minus"));
        assert!(reserved("win.zoom-reset", "<Primary>0"));
        // Go to File, so a file is one chord away from a shell as it is from a note.
        assert!(reserved("win.palette-files", "<Primary>e"));
        assert!(reserved("win.fold", "<Primary>braceleft"));
        assert!(reserved("win.unfold", "<Primary>braceright"));
        // The shell's: plain Ctrl, function keys, and the chords readline reaches for most.
        for (action, accel) in [
            ("win.save", "<Primary>s"),
            ("win.duplicate-line", "<Primary>d"),
            ("win.next-occurrence", "<Alt>j"),
            ("win.toggle-comment", "<Primary>k"),
            ("win.delete-line", "<Primary>l"),
            ("win.palette-commands", "<Primary>p"),
            ("win.find-previous", "<Shift>F3"),
            ("win.menu", "F10"),
        ] {
            assert!(!reserved(action, accel), "{action} eats {accel}");
        }
    }

    /// A terminal editor has Vim's and Helix's `Ctrl+W`, `Ctrl+E` and `Ctrl+J` to itself, and
    /// leaves the window the rest of what a shell leaves it.
    #[test]
    fn an_editor_keeps_only_window_chords() {
        for (action, accel) in [
            ("win.close-tab", "<Primary>w"),
            ("win.palette-files", "<Primary>e"),
            ("win.terminal", "<Primary>j"),
        ] {
            assert!(installed(action, accel, Keys::Shell, false, &[]));
            assert!(
                !installed(action, accel, Keys::Editor, false, &[]),
                "{action}"
            );
        }
        for (action, accel) in [
            ("win.next-tab", "<Primary>Tab"),
            ("win.palette-commands", "<Primary><Shift>p"),
            ("win.zoom-in", "<Primary>plus"),
            ("win.fullscreen", "F11"),
            ("win.move-tab-left", "<Shift><Alt>Left"),
            ("win.close-tab", "<Primary><Shift>w"),
        ] {
            assert!(
                installed(action, accel, Keys::Editor, false, &[]),
                "{action}"
            );
        }
        assert!(!installed(
            "win.save",
            "<Primary>s",
            Keys::Editor,
            false,
            &[]
        ));
        // Forward All Keys hands it all but Copy and Paste in Terminal, as it does a shell.
        assert!(!installed(
            "win.next-tab",
            "<Primary>Tab",
            Keys::Editor,
            true,
            &[]
        ));
        assert!(installed(
            "win.terminal-copy",
            "<Control><Shift>c",
            Keys::Editor,
            true,
            &[]
        ));
    }

    /// Forwarding every key leaves the window Copy and Paste in Terminal alone: the reserved set
    /// goes to the shell with the rest of the table.
    #[test]
    fn a_shell_given_every_key_keeps_only_copy_and_paste() {
        assert!(kept("win.terminal-copy", "<Control><Shift>c", true));
        assert!(kept("win.terminal-paste", "<Control><Shift>v", true));
        for (action, accel) in [
            ("win.close-tab", "<Primary>w"),
            ("win.next-tab", "<Primary>Tab"),
            ("win.palette-files", "<Primary>e"),
            ("win.palette-commands", "<Primary><Shift>p"),
            ("win.fullscreen", "F11"),
        ] {
            assert!(!kept(action, accel, true), "{action} eats {accel}");
            assert!(
                kept(action, accel, false),
                "{action} is reserved when capturing"
            );
        }
    }

    /// A rebound chord follows the same rule as the default it replaced, because the filter reads
    /// the spelling in force rather than the table's.
    #[test]
    fn a_rebound_chord_follows_the_same_rule() {
        let mut config = Config::default();
        config.shortcuts.insert(
            "win.save".to_string(),
            vec!["<Control><Shift>s".to_string()],
        );
        for accel in accels_for(&config, "win.save") {
            assert!(reserved("win.save", &accel));
        }
        // The other direction: Close Tab moved off Ctrl+W is still Close Tab, and still reserved.
        config
            .shortcuts
            .insert("win.close-tab".to_string(), vec!["<Control>y".to_string()]);
        for accel in accels_for(&config, "win.close-tab") {
            assert!(reserved("win.close-tab", &accel));
        }
        // A user's command follows the general rule: its Control and Shift chord stays the
        // window's in a shell, any other goes to the shell.
        let command = crate::commands::action(0);
        assert!(reserved(&command, "<Control><Shift>k"));
        assert!(!reserved(&command, "<Alt>k"));
    }

    /// The chords DESIGN.md's never-bind list reserves, as they are spelled in an accelerator.
    /// `Super`+anything and `Ctrl+Alt`+anything are patterns rather than chords, so they are not
    /// here; nothing binds a modifier by itself.
    const NEVER_BIND: &[&str] = &[
        "<Alt>Tab",
        "<Alt>F4",
        "<Alt>F7",
        "<Alt>F8",
        "F1",
        "<Control><Shift>u",
        "<Control>space",
        "<Control>z",
        "<Control>y",
        "<Control>a",
        "<Control>x",
        "<Control>c",
        "<Control>v",
        "<Alt>Up",
        "<Alt>Down",
        "<Control>Home",
        "<Control>End",
        "<Control><Shift>Home",
        "<Control><Shift>End",
    ];

    /// Ensure AdwTabView capture shortcuts do not overlap actions or editor built-ins.
    ///
    /// Its shortcuts are absent from `ACTIONS` and run before focused widgets, so overlaps
    /// would silently replace document navigation or compete with application actions.
    #[test]
    fn the_tab_bar_keeps_no_chord_that_is_ours_or_forbidden() {
        for (accel, what) in panes::widget_chords() {
            for (name, _, accels) in ACTIONS {
                assert!(
                    !accels.contains(&accel),
                    "{accel} is {name} and AdwTabView's {what}"
                );
            }
            assert!(
                !NEVER_BIND.contains(&accel),
                "AdwTabView holds {accel} for {what}, which the never-bind list reserves"
            );
        }
    }

    /// Keep PDF reader commands in the palette without application accelerators.
    ///
    /// Their tab-local controller owns Space, arrows and Undo. Global bindings would intercept
    /// normal typing and text Undo before the focused widget.
    #[test]
    fn the_paging_commands_are_listed_and_carry_no_accelerator() {
        for action in [
            "win.pdf-next-page",
            "win.pdf-previous-page",
            "win.pdf-undo",
            "win.pdf-redo",
            "win.pdf-cut",
            "win.pdf-paste",
            "win.pdf-duplicate",
            "win.pdf-delete",
            "win.pdf-select-all",
            "win.diagram-undo",
            "win.diagram-redo",
            "win.diagram-delete",
            "win.diagram-delete-all",
            "win.diagram-select-all",
            "win.diagram-copy",
            "win.diagram-cut",
            "win.diagram-paste",
            "win.diagram-edit-label",
            "win.diagram-next-page",
            "win.diagram-previous-page",
            "win.notebook-undo",
            "win.notebook-redo",
            "win.notebook-insert-above",
            "win.notebook-insert-below",
            "win.notebook-move-up",
            "win.notebook-move-down",
            "win.notebook-split",
            "win.notebook-run-advance",
        ] {
            let row = ACTIONS.iter().find(|(name, _, _)| *name == action);
            let (_, _, accels) = row.unwrap_or_else(|| panic!("{action} is not in ACTIONS"));
            assert!(
                accels.is_empty(),
                "{action} would be a window-wide accelerator over every typing key"
            );
        }
    }

    /// A session's chord and the one it shadows meanwhile are the only two a chord may have.
    #[test]
    fn no_two_actions_claim_the_same_accelerator() {
        let mut seen = std::collections::HashMap::<&str, Vec<&str>>::new();
        for (name, _, accels) in ACTIONS {
            for accel in *accels {
                let holders = seen.entry(*accel).or_default();
                if let Some(other) = holders.iter().find(|other| !may_share(other, name)) {
                    panic!("{accel} is bound to both {other} and {name}");
                }
                holders.push(name);
            }
        }
    }

    /// While a session runs its chords are the window's to hear, never the table's, and
    /// Presentation, Primary Menu and Fullscreen give up the ones they share; nothing else does.
    #[test]
    fn a_running_session_takes_f5_from_presentation_alone() {
        let f5 = ["F5".to_string()];
        assert!(!installed("win.present", "F5", Keys::Tab, false, &f5));
        assert!(installed("win.present", "F5", Keys::Tab, false, &[]));
        for keys in [Keys::Tab, Keys::Shell, Keys::Editor, Keys::Elsewhere] {
            for shadowed in [&f5[..], &[]] {
                let continues = installed("win.debug-continue", "F5", keys, false, shadowed);
                assert!(!continues, "{keys:?}");
            }
        }
        assert!(installed(
            "win.find-next",
            "F3",
            Keys::Tab,
            false,
            &["F3".to_string()]
        ));
    }
}

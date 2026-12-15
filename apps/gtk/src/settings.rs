//! Preferences with immediate saving and change notifications, following GNOME convention.
//!
//! Shared config, vault and `on_change` are supplied by the caller, avoiding a dependency
//! on `App`.

use crate::editors;
use accent_core::config::{
    Config, CustomCommand, DebugTerminal, Editor, FocusMode, PaperSize, Theme, VaultConfig,
};
use adw::prelude::*;
use gtk::{gio, glib, pango};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// The theme choices, in the order the combo row lists them.
const THEMES: [(Theme, &str); 4] = [
    (Theme::System, "System"),
    (Theme::Light, "Light"),
    (Theme::Dark, "Dark"),
    (Theme::Solarized, "Solarized"),
];

/// The focus mode levels, in the order the combo row lists them, each with what it fades.
const FOCUS_MODES: [(FocusMode, &str, &str); 3] = [
    (
        FocusMode::None,
        "None",
        "Keep the interface visible while typing",
    ),
    (
        FocusMode::Medium,
        "Medium",
        "Fade toolbars and sidebar while typing",
    ),
    (
        FocusMode::High,
        "High",
        "Also dim surrounding text and other panes",
    ),
];

/// The papers a note's PDF and the printouts are laid out on, in the order the combo row lists
/// them: the locale's first, as GTK's print dialog picks it.
const PAPER_SIZES: [(PaperSize, &str); 5] = [
    (PaperSize::Automatic, "Automatic"),
    (PaperSize::A4, "A4"),
    (PaperSize::Letter, "Letter"),
    (PaperSize::Legal, "Legal"),
    (PaperSize::A5, "A5"),
];

/// Where a debugged program's terminal opens, in the order the combo row lists them, named as the
/// tab menu's splits are.
const DEBUG_TERMINALS: [(DebugTerminal, &str); 5] = [
    (DebugTerminal::Same, "Same Pane"),
    (DebugTerminal::Right, "Split Right"),
    (DebugTerminal::Left, "Split Left"),
    (DebugTerminal::Up, "Split Up"),
    (DebugTerminal::Down, "Split Down"),
];

/// Cached Preferences dialog, built before its first opening to reduce main-thread
/// work during the presentation animation (`ACCENT_BENCH_SWITCHER=prefs`).
pub struct Preferences {
    dialog: adw::PreferencesDialog,
    rows: Rc<Rows>,
}

impl Preferences {
    /// `root` enables per-vault settings; `None` omits that group for standalone files. `local`
    /// says the vault is on this machine, whose folders the agent's can be picked from.
    /// `on_change` applies edits live after config is saved.
    pub fn new(
        config: Rc<RefCell<Config>>,
        root: Option<PathBuf>,
        local: bool,
        on_change: impl Fn(&Config) + 'static,
    ) -> Preferences {
        let on_change: Rc<dyn Fn(&Config)> = Rc::new(on_change);
        let dialog = adw::PreferencesDialog::builder()
            .title("Preferences")
            .build();
        let rows = fill(&dialog, &config, &root, local, &on_change);

        // A config taken in from the file sets the rows whose values it moved, as a reset does.
        // The action hangs off the dialog, and the rows hold their widgets weakly.
        let action = gio::SimpleAction::new("reload", None);
        action.connect_activate({
            let rows = rows.clone();
            move |_, _| rows.refresh()
        });
        let actions = gio::SimpleActionGroup::new();
        actions.add_action(&action);
        dialog.insert_action_group("preferences", Some(&actions));
        crate::dialogs::close_on_outside_press(dialog.upcast_ref());
        crate::dialogs::unfocus_on_background_press(dialog.upcast_ref());
        Preferences { dialog, rows }
    }

    /// Show the dialog, its rows set to the config first: a value moved while it was shut, by a
    /// hand edit or the palette, shows as it now is.
    pub fn present(&self, parent: &impl IsA<gtk::Widget>) {
        self.rows.refresh();
        self.dialog.present(Some(parent));
    }
}

/// What the rows are built from and write to, and how each is set from the config again. A row
/// reads its value as it is built and follows the config from then on, so a value moved elsewhere
/// changes only the rows showing it, where a new page of rows cost an opening as much as the
/// first one did (`ACCENT_BENCH_SWITCHER=prefs`).
struct Rows {
    config: Rc<RefCell<Config>>,
    save: Rc<dyn Fn()>,
    /// Set while the rows are set from the config, when what a row's handler would write is
    /// already there.
    quiet: Cell<bool>,
    /// What sets each row from the config, holding it weakly: its handlers hold these rows.
    setters: RefCell<Vec<Setter>>,
}

/// Sets a row from the config.
type Setter = Box<dyn Fn(&mut Config)>;

impl Rows {
    /// Change the config as a row asks and write it, unless the row is being set from it.
    fn set(&self, change: impl FnOnce(&mut Config)) {
        if self.quiet.get() {
            return;
        }
        change(&mut self.config.borrow_mut());
        (self.save)();
    }

    /// Set `row` from the config through `show` at each [`refresh`](Self::refresh).
    fn follow<W: IsA<glib::Object>>(&self, row: &W, show: impl Fn(&W, &mut Config) + 'static) {
        let row = row.downgrade();
        self.setters.borrow_mut().push(Box::new(move |config| {
            if let Some(row) = row.upgrade() {
                show(&row, config);
            }
        }));
    }

    /// Set every row to what the config holds, writing nothing back. A row given the value it
    /// shows changes nothing, so only the rows whose value moved are drawn again.
    fn refresh(&self) {
        let mut config = self.config.borrow().clone();
        self.quiet.set(true);
        for set in self.setters.borrow().iter() {
            set(&mut config);
        }
        self.quiet.set(false);
    }
}

/// Save preferences, logging failures without interrupting the already-applied UI change.
///
/// Do not overwrite external edits. `Shell::config_file_changed` merges them with current
/// changes or warns about invalid config; the refusal here stays at debug level.
pub fn save(config: &Config) {
    match config.save() {
        Ok(true) => {}
        Ok(false) => tracing::debug!("config.toml changed on disk; the write waits for it"),
        Err(e) => tracing::warn!("saving config: {e:#}"),
    }
}

/// The action a Preferences dialog answers by setting its rows from the config ([`reload`]).
const RELOAD: &str = "preferences.reload";

/// Set an open Preferences dialog's rows from a config taken in from the file. Ignore dialogs
/// without the reload action.
pub fn reload(dialog: &adw::Dialog) {
    let _ = dialog.activate_action(RELOAD, None);
}

/// How many groups the dialog's first opening shows in the frame that shows it: Appearance and
/// Match Colours, the top of the dialog.
const SHOWN_FIRST: usize = 2;

/// Build the dialog's one page from `config`; from then on its rows follow the config ([`Rows`]).
fn fill(
    dialog: &adw::PreferencesDialog,
    config: &Rc<RefCell<Config>>,
    root: &Option<PathBuf>,
    local: bool,
    on_change: &Rc<dyn Fn(&Config)>,
) -> Rc<Rows> {
    // The config is cloned out of the cell before saving, so `on_change` is free to borrow it
    // again without meeting an outstanding borrow of ours.
    let save: Rc<dyn Fn()> = Rc::new({
        let (config, on_change) = (config.clone(), on_change.clone());
        move || {
            let snapshot = config.borrow().clone();
            save(&snapshot);
            on_change(&snapshot);
        }
    });
    let rows = Rc::new(Rows {
        config: config.clone(),
        save,
        quiet: Cell::new(false),
        setters: RefCell::default(),
    });

    let mut groups = vec![
        appearance_group(&rows),
        recolour_group(&rows),
        editor_group(&rows),
        files_group(&rows),
        git_group(&rows),
        pdf_group(&rows),
        graph_group(&rows),
        diagram_group(&rows),
        terminal_group(&rows),
        commands_group(&rows),
    ];
    if let Some(root) = root {
        groups.push(vault_group(dialog, &rows, root, local));
    }
    groups.push(reset_group(dialog, &rows));
    let page = adw::PreferencesPage::new();
    for group in &groups {
        page.add(group);
    }
    stage(dialog, &page, &groups[SHOWN_FIRST..]);
    crate::widgets::smooth_wheels(page.upcast_ref());
    dialog.add(&page);
    rows
}

/// Hide `later` until the page's first frame is drawn, then show one a frame. GTK styles and lays
/// out a page never shown in the frame that shows it, which held the dialog's first opening about
/// three times as long as a reopening before its animation could run (main-thread CPU,
/// `ACCENT_BENCH_SWITCHER=prefs`); the groups below the first screen come in while it fades in.
///
/// `dialog` takes its height from the page as it is presented, which opened it at the height of
/// the groups shown first: that frame gives it the window's instead, which the sheet fits into the
/// window as it fits a reopening's whole page, and once every group is in it measures the page
/// again.
fn stage(
    dialog: &adw::PreferencesDialog,
    page: &adw::PreferencesPage,
    later: &[adw::PreferencesGroup],
) {
    for group in later {
        group.set_visible(false);
    }
    let later: RefCell<Vec<_>> = RefCell::new(later.iter().rev().map(|g| g.downgrade()).collect());
    let first = Cell::new(true);
    // Weak: the page holds this callback and the dialog holds the page.
    let dialog = dialog.downgrade();
    // A tick callback runs from the frame that shows the page first, its first opening, ahead of
    // that frame's layout.
    page.add_tick_callback(move |page, _| {
        let Some(dialog) = dialog.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if first.replace(false) {
            if let Some(window) = page.root() {
                dialog.set_content_height(window.height());
            }
            return glib::ControlFlow::Continue;
        }
        match later.borrow_mut().pop() {
            Some(group) => {
                if let Some(group) = group.upgrade() {
                    group.set_visible(true);
                }
                glib::ControlFlow::Continue
            }
            None => {
                dialog.set_content_height(-1);
                glib::ControlFlow::Break
            }
        }
    });
}

// ------------------------------------------------------------------------------- appearance

fn appearance_group(rows: &Rc<Rows>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title("Appearance").build();

    let chosen = rows.config.borrow().theme;
    let names: Vec<&str> = THEMES.iter().map(|(_, name)| *name).collect();
    let row = adw::ComboRow::builder()
        .title("Theme")
        .subtitle("Solarized follows system appearance")
        .model(&gtk::StringList::new(&names))
        .selected(index_of(chosen))
        .build();
    row.connect_selected_notify({
        let rows = rows.clone();
        move |r| {
            let Some((theme, _)) = THEMES.get(r.selected() as usize) else {
                return;
            };
            rows.set(|c| c.theme = *theme);
        }
    });
    rows.follow(&row, |row, c| row.set_selected(index_of(c.theme)));
    group.add(&row);

    // The subtitle follows the pick, so the row says what the chosen level will fade.
    let chosen = focus_index(rows.config.borrow().focus_mode);
    let names: Vec<&str> = FOCUS_MODES.iter().map(|(_, name, _)| *name).collect();
    let focus = adw::ComboRow::builder()
        .title("Focus Mode")
        .subtitle(FOCUS_MODES[chosen as usize].2)
        .model(&gtk::StringList::new(&names))
        .selected(chosen)
        .build();
    focus.connect_selected_notify({
        let rows = rows.clone();
        move |r| {
            let Some((mode, _, what)) = FOCUS_MODES.get(r.selected() as usize) else {
                return;
            };
            r.set_subtitle(what);
            rows.set(|c| c.focus_mode = *mode);
        }
    });
    rows.follow(&focus, |row, c| row.set_selected(focus_index(c.focus_mode)));
    group.add(&focus);
    group
}

/// A switch for each kind of file a dark or Solarized theme recolours. Off, a kind's files show as
/// they are, and its Invert command recolours one of them instead.
fn recolour_group(rows: &Rc<Rows>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title("Match Colours to Theme")
        .build();
    let switches: [(&str, Option<&str>, Switch); 3] = [
        (
            "Images",
            Some("Scans, plots and screenshots. Photos keep their colours"),
            |c| &mut c.recolour.images,
        ),
        ("PDFs", None, |c| &mut c.recolour.pdfs),
        ("Diagrams", Some("On the canvas and in notes"), |c| {
            &mut c.recolour.diagrams
        }),
    ];
    for (title, subtitle, field) in switches {
        group.add(&switch_row(rows, title, subtitle, field));
    }
    group
}

/// A switch's value in the config.
type Switch = fn(&mut Config) -> &mut bool;

/// A switch row for `field`.
fn switch_row(
    rows: &Rc<Rows>,
    title: &str,
    subtitle: Option<&str>,
    field: Switch,
) -> adw::SwitchRow {
    let row = adw::SwitchRow::builder()
        .title(title)
        .active(*field(&mut rows.config.borrow_mut()))
        .build();
    if let Some(subtitle) = subtitle {
        row.set_subtitle(subtitle);
    }
    row.connect_active_notify({
        let rows = rows.clone();
        move |r| rows.set(|c| *field(c) = r.is_active())
    });
    rows.follow(&row, move |row, c| row.set_active(*field(c)));
    row
}

/// Return `theme`'s index in [`THEMES`] for the selected row.
fn index_of(theme: Theme) -> u32 {
    THEMES.iter().position(|(t, _)| *t == theme).unwrap_or(0) as u32
}

/// Where `mode` sits in [`FOCUS_MODES`].
fn focus_index(mode: FocusMode) -> u32 {
    FOCUS_MODES
        .iter()
        .position(|(m, ..)| *m == mode)
        .unwrap_or(0) as u32
}

// ----------------------------------------------------------------------------------- editor

/// Text Editor: accent's own, the terminal editors the shell finds, and the one picked marked
/// where the shell finds no such program; a custom command, which only `config.toml` sets, is
/// listed while it is picked. The shell is asked once the row is first shown
/// ([`editors::installed`]), so a window that never opens Preferences never asks it.
fn text_editor_row(rows: &Rc<Rows>) -> adw::ComboRow {
    let row = adw::ComboRow::builder()
        .title("Text Editor")
        .subtitle("A terminal editor opens files in a terminal tab")
        .build();
    // What each line of the model picks, and whether the model is being replaced, whose
    // selection changes say nothing about the reader's pick.
    let listed: Rc<RefCell<Vec<Editor>>> = Rc::default();
    let filling = Rc::new(Cell::new(false));
    // The shell's answer, once it has given one, which a pick moved elsewhere is listed against.
    let found: Rc<RefCell<Option<Vec<editors::Found>>>> = Rc::default();
    let fill = Rc::new({
        let (config, listed, filling) = (rows.config.clone(), listed.clone(), filling.clone());
        move |row: &adw::ComboRow, found: Option<&[editors::Found]>| {
            let chosen = config.borrow().editor;
            let mut items = vec![(Editor::Accent, editors::name(Editor::Accent).to_string())];
            let found = found.map(|found| found.iter().map(|(editor, _)| *editor));
            let answered = found.is_some();
            items.extend(
                found
                    .into_iter()
                    .flatten()
                    .map(|e| (e, editors::name(e).into())),
            );
            if items.iter().all(|(editor, _)| *editor != chosen) {
                let name = editors::name(chosen);
                items.push((
                    chosen,
                    match answered && chosen != Editor::Custom {
                        true => format!("{name} (not found)"),
                        false => name.to_string(),
                    },
                ));
            }
            let names: Vec<&str> = items.iter().map(|(_, name)| name.as_str()).collect();
            filling.set(true);
            row.set_model(Some(&gtk::StringList::new(&names)));
            let at = items.iter().position(|(editor, _)| *editor == chosen);
            row.set_selected(at.unwrap_or(0) as u32);
            filling.set(false);
            *listed.borrow_mut() = items.into_iter().map(|(editor, _)| editor).collect();
        }
    });
    fill(&row, None);
    row.connect_selected_notify({
        let (rows, listed) = (rows.clone(), listed.clone());
        move |r| {
            let picked = listed.borrow().get(r.selected() as usize).copied();
            if filling.get() || picked.is_none_or(|e| e == rows.config.borrow().editor) {
                return;
            }
            rows.set(|c| c.editor = picked.unwrap_or_default());
        }
    });
    rows.follow(&row, {
        let (fill, found) = (fill.clone(), found.clone());
        move |row, c| {
            if listed.borrow().get(row.selected() as usize) != Some(&c.editor) {
                fill(row, found.borrow().as_deref());
            }
        }
    });
    let asked = Cell::new(false);
    row.connect_map(move |row| {
        if asked.replace(true) {
            return;
        }
        let (row, fill, found) = (row.downgrade(), fill.clone(), found.clone());
        editors::installed(None, move |answer| {
            found.replace(Some(answer.to_vec()));
            if let Some(row) = row.upgrade() {
                fill(&row, Some(answer));
            }
        });
    });
    row
}

/// Paper Size: what a note's PDF and every printout are laid out on (`export::page_setup`).
fn paper_size_row(rows: &Rc<Rows>) -> adw::ComboRow {
    let at = |size: PaperSize| {
        (PAPER_SIZES.iter())
            .position(|(s, _)| *s == size)
            .unwrap_or(0) as u32
    };
    let names: Vec<&str> = PAPER_SIZES.iter().map(|(_, name)| *name).collect();
    let row = adw::ComboRow::builder()
        .title("Paper Size")
        .subtitle("Paper for printing and PDF export")
        .model(&gtk::StringList::new(&names))
        .selected(at(rows.config.borrow().paper_size))
        .build();
    row.connect_selected_notify({
        let rows = rows.clone();
        move |r| {
            if let Some((size, _)) = PAPER_SIZES.get(r.selected() as usize) {
                rows.set(|c| c.paper_size = *size);
            }
        }
    });
    rows.follow(&row, move |row, c| row.set_selected(at(c.paper_size)));
    row
}

fn editor_group(rows: &Rc<Rows>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title("Editor").build();

    group.add(&text_editor_row(rows));
    group.add(&font_row(
        rows,
        "Document Font",
        |c| &mut c.editor_font,
        crate::editor::default_font,
    ));
    group.add(&font_row(
        rows,
        "Preview Font",
        |c| &mut c.preview_font,
        crate::platform::document_font,
    ));

    // A share rather than a pixel count: the same setting has to read the same on a laptop and on
    // a wide monitor, and the editor is not the window (the sidebar and the preview take theirs).
    // The minimum is 30 % because below that the editor's own floor takes over and the number
    // would stop meaning anything.
    group.add(&spin_row(
        rows,
        (
            "Column Width",
            "Document width as a percentage of the editor",
        ),
        (30.0, 100.0, 5.0),
        |c| &mut c.column_width,
    ));
    group.add(&switch_row(
        rows,
        "Full-Width Preview",
        Some("Use the full preview width"),
        |c| &mut c.full_width_preview,
    ));
    group.add(&paper_size_row(rows));
    // Columns rather than a choice of 2/4/8: the number is what a tab character is worth on
    // screen, and a language whose house style is three of them is not ours to rule out.
    group.add(&spin_row(
        rows,
        ("Indent Width", "Columns per indent"),
        (1.0, 16.0, 1.0),
        |c| &mut c.indent_width,
    ));
    group.add(&switch_row(
        rows,
        "Indent Lists with Tabs",
        Some("Nest list items with a tab instead of spaces"),
        |c| &mut c.indent_lists_with_tabs,
    ));
    let switches: [(&str, &str, Switch); 5] = [
        (
            "Spell Checking",
            "Underline misspelled words as you type",
            |c| &mut c.spellcheck,
        ),
        (
            "Word Suggestions",
            "Suggest words from the document and dictionary",
            |c| &mut c.word_suggestions,
        ),
        (
            "Ghost Text",
            "Complete lines using your vault. Press Tab to accept",
            |c| &mut c.ghost_text,
        ),
        (
            "Line Numbers",
            "Show line numbers beside the document",
            |c| &mut c.line_numbers,
        ),
        (
            "Minimap",
            "Replace the scrollbar with a document overview",
            |c| &mut c.minimap,
        ),
    ];
    for (title, subtitle, field) in switches {
        group.add(&switch_row(rows, title, Some(subtitle), field));
    }
    group
}

/// A spin row for `field`, titled and subtitled, over a range and step.
fn spin_row(
    rows: &Rc<Rows>,
    (title, subtitle): (&str, &str),
    (min, max, step): (f64, f64, f64),
    field: fn(&mut Config) -> &mut u32,
) -> adw::SpinRow {
    let row = adw::SpinRow::with_range(min, max, step);
    row.set_title(title);
    row.set_subtitle(subtitle);
    row.set_value(f64::from(*field(&mut rows.config.borrow_mut())));
    row.connect_value_notify({
        let rows = rows.clone();
        move |r| rows.set(|c| *field(c) = r.value().round() as u32)
    });
    rows.follow(&row, move |row, c| row.set_value(f64::from(*field(c))));
    row
}

/// A font row: `field` of the config, a font button and a Reset back to `default`, which
/// `None` stands for.
fn font_row(
    rows: &Rc<Rows>,
    title: &str,
    field: fn(&mut Config) -> &mut Option<String>,
    default: fn() -> String,
) -> adw::ActionRow {
    let chosen = field(&mut rows.config.borrow_mut()).clone();
    let row = adw::ActionRow::builder()
        .title(title)
        .subtitle(font_subtitle(chosen.as_deref(), default))
        // Font names and vault paths are plain text, not Pango markup.
        .use_markup(false)
        .build();

    let button = gtk::FontDialogButton::new(Some(gtk::FontDialog::new()));
    button.set_level(gtk::FontLevel::Font);
    button.set_valign(gtk::Align::Center);
    button.set_font_desc(&drawn(&button, &chosen.clone().unwrap_or_else(default)));

    // An icon rather than the word: the row already carries a font button whose label is the
    // whole font name, and two text buttons beside it leave the name nowhere to go on a narrow
    // dialog. `edit-clear-symbolic` is GNOME Settings' Reset Shortcut, a setting cleared back to
    // its default, which is what this does; the tooltip is what keeps it discoverable (DESIGN.md,
    // Iconography). Hidden rather than greyed while the system font is in use, as there is
    // nothing to go back to.
    let reset = gtk::Button::builder()
        .icon_name("edit-clear-symbolic")
        .tooltip_text("Use System Font")
        .valign(gtk::Align::Center)
        .visible(chosen.is_some())
        .build();
    reset.add_css_class("flat");

    // Set while the button is handed a font rather than one picked in it, the system font by
    // Reset or the config's by a refresh, so the ::font-desc notification that follows is not
    // stored as a deliberate choice.
    let setting = Rc::new(Cell::new(false));
    // The font the row shows, `None` for the default, which a refresh sets the row from the
    // config only where it differs from: a family drawn in another one's place is not a change.
    let shown = Rc::new(RefCell::new(chosen));

    button.connect_font_desc_notify({
        let (rows, row, reset, setting, shown) = (
            rows.clone(),
            row.clone(),
            reset.clone(),
            setting.clone(),
            shown.clone(),
        );
        move |b| {
            let Some(desc) = b.font_desc().filter(|_| !setting.get()) else {
                return;
            };
            let font = desc.to_str().to_string();
            shown.replace(Some(font.clone()));
            row.set_subtitle(&font_subtitle(Some(&font), default));
            reset.set_visible(true);
            rows.set(|c| *field(c) = Some(font));
        }
    });

    reset.connect_clicked({
        let (rows, row, button, setting, shown) = (
            rows.clone(),
            row.clone(),
            button.clone(),
            setting.clone(),
            shown.clone(),
        );
        move |b| {
            shown.replace(None);
            // ponytail: GtkFontDialogButton has no "unset", so Reset shows the system font while
            // the config says None. Both mean the same thing to the view.
            setting.set(true);
            button.set_font_desc(&drawn(&button, &default()));
            setting.set(false);
            row.set_subtitle(&font_subtitle(None, default));
            // The keyboard stays in the row rather than leaving with the hidden button.
            button.grab_focus();
            b.set_visible(false);
            rows.set(|c| *field(c) = None);
        }
    });

    rows.follow(&row, {
        let (button, reset) = (button.downgrade(), reset.downgrade());
        move |row, c| {
            let font = field(c).clone();
            let (Some(button), Some(reset)) = (button.upgrade(), reset.upgrade()) else {
                return;
            };
            if *shown.borrow() == font {
                return;
            }
            setting.set(true);
            button.set_font_desc(&drawn(&button, &font.clone().unwrap_or_else(default)));
            setting.set(false);
            row.set_subtitle(&font_subtitle(font.as_deref(), default));
            reset.set_visible(font.is_some());
            shown.replace(font);
        }
    });

    // Left of the font button, so the button keeps its place as Reset comes and goes.
    row.add_suffix(&reset);
    row.add_suffix(&button);
    row
}

/// `font` in the family Pango draws it with: a family the font map lacks falls back to another,
/// and the button would otherwise read "None" for the one it cannot find.
fn drawn(button: &gtk::FontDialogButton, font: &str) -> pango::FontDescription {
    let mut desc = pango::FontDescription::from_string(font);
    let used = button.pango_context().load_font(&desc);
    if let Some(family) = used.and_then(|font| font.describe().family()) {
        desc.set_family(&family);
    }
    desc
}

/// What the font row says under its title: the chosen font, or the default it follows.
fn font_subtitle(font: Option<&str>, default: fn() -> String) -> String {
    match font {
        Some(f) => f.to_string(),
        None => format!("{} (default)", default()),
    }
}

// ------------------------------------------------------------------------------------ files

fn files_group(rows: &Rc<Rows>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title("Files").build();

    // How the tree lists, which is no single row's business — so it is a preference rather than
    // an item on the menu a right-click over one row opens. `win.show-hidden-files` in the
    // palette toggles the same value.
    group.add(&switch_row(
        rows,
        "Show Hidden Files",
        Some("Show files and folders with names starting with a dot"),
        |c| &mut c.show_hidden,
    ));
    // Every vault's: the sort itself is the vault's, picked on the tree's Sort Files menu.
    group.add(&switch_row(
        rows,
        "Sort Folders Among Files",
        Some("Order folders like files instead of keeping them on top"),
        |c| &mut c.folders_among_files,
    ));
    group.add(&switch_row(
        rows,
        "Colour Changed Files",
        Some("Use the accent colour for changes and green for new files"),
        |c| &mut c.git_tint,
    ));
    group.add(&switch_row(
        rows,
        "Follow Links into Other Windows",
        Some("Show a linked file in the window that already has it open"),
        |c| &mut c.follow_links_into_windows,
    ));
    // Signed for its -1, so not `spin_row`'s.
    let limit = adw::SpinRow::with_range(-1.0, 1024.0, 1.0);
    limit.set_title("File Size Limit");
    limit.set_subtitle("Largest text file to open, in MiB, or -1 for any size");
    limit.set_value(f64::from(rows.config.borrow().text_limit_mib));
    limit.connect_value_notify({
        let rows = rows.clone();
        move |r| rows.set(|c| c.text_limit_mib = r.value().round() as i32)
    });
    rows.follow(&limit, |row, c| row.set_value(f64::from(c.text_limit_mib)));
    group.add(&limit);
    group
}

// -------------------------------------------------------------------------------------- git

fn git_group(rows: &Rc<Rows>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title("Git").build();
    group.add(&switch_row(
        rows,
        "Group Changes by Folder",
        Some("Organise changes by folder in the Git pane"),
        |c| &mut c.git_tree,
    ));
    group
}

// -------------------------------------------------------------------------------------- pdf

fn pdf_group(rows: &Rc<Rows>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title("PDF").build();
    group.add(&switch_row(
        rows,
        "Draw with the Mouse",
        Some("Even when a pen is attached"),
        |c| &mut c.drawing.mouse,
    ));
    group
}

// ------------------------------------------------------------------------------------ graph

fn graph_group(rows: &Rc<Rows>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title("Graph").build();
    group.add(&switch_row(
        rows,
        "Open Found Files",
        Some("Enter in the graph's find bar opens each match beside the graph"),
        |c| &mut c.graph_find_opens,
    ));
    group
}

// ---------------------------------------------------------------------------------- diagram

fn diagram_group(rows: &Rc<Rows>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title("Diagrams").build();
    group.add(&switch_row(
        rows,
        "Offset Copies",
        Some("Paste and Duplicate place a copy a step off the original"),
        |c| &mut c.diagram.paste_offset,
    ));
    group
}

// --------------------------------------------------------------------------------- terminal

fn terminal_group(rows: &Rc<Rows>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title("Terminal").build();

    // Off, a focused shell leaves the window a small reserved set of chords (`actions::kept`).
    group.add(&switch_row(
        rows,
        "Forward All Keys",
        Some("Send all keys except copy, paste and Ctrl+Page Up/Down"),
        |c| &mut c.forward_keys_to_terminal,
    ));

    // Off, everything kept goes at once (`terminal::keep_output`): a shell's output often holds
    // secrets, written here in plain text.
    group.add(&switch_row(
        rows,
        "Restore Terminal Output",
        Some("Show each shell's output again after a restart"),
        |c| &mut c.restore_terminal_output,
    ));

    let at = |place: DebugTerminal| {
        (DEBUG_TERMINALS.iter())
            .position(|(p, _)| *p == place)
            .unwrap_or(0) as u32
    };
    let names: Vec<&str> = DEBUG_TERMINALS.iter().map(|(_, name)| *name).collect();
    let place = adw::ComboRow::builder()
        .title("Debug Terminal")
        .subtitle("Pane for the debug terminal and console")
        .model(&gtk::StringList::new(&names))
        .selected(at(rows.config.borrow().debug_terminal))
        .build();
    place.connect_selected_notify({
        let rows = rows.clone();
        move |r| {
            if let Some((place, _)) = DEBUG_TERMINALS.get(r.selected() as usize) {
                rows.set(|c| c.debug_terminal = *place);
            }
        }
    });
    rows.follow(&place, move |row, c| row.set_selected(at(c.debug_terminal)));
    group.add(&place);

    group
}

// --------------------------------------------------------------------------------- commands

/// The user's own commands (`[[commands]]`): a row each, its name over its command line, opening
/// on the two, Run Sandboxed and Remove; Add Command puts a new one at the end, opened. A command's
/// shortcut is set from Run Command, as any command's is.
fn commands_group(rows: &Rc<Rows>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title("Commands").build();
    let shown: Rc<RefCell<Drawn>> = Rc::default();
    command_rows(&group, &shown, rows, None);
    // Drawn again only once the commands moved elsewhere, so an opened row stays open. Weak: the
    // rows hold this.
    let weak = Rc::downgrade(rows);
    rows.follow(&group, move |group, c| {
        if let Some(rows) = weak.upgrade()
            && shown.borrow().from != drawn_from(c)
        {
            command_rows(group, &shown, &rows, None);
        }
    });
    group
}

/// The command rows on the page, and what of the config they show.
#[derive(Default)]
struct Drawn {
    rows: Vec<glib::WeakRef<gtk::Widget>>,
    from: Vec<CustomCommand>,
}

/// What the command rows show: the commands.
fn drawn_from(config: &Config) -> Vec<CustomCommand> {
    config.commands.clone()
}

/// Change the commands, write them and draw their rows again, the one at the index opened.
type Redo = dyn Fn(&dyn Fn(&mut Vec<CustomCommand>), Option<usize>);

/// Put `group`'s rows in `shown` back from the config, the command at `open` opened: after an
/// add or a removal, so each row's index is the command's again. Weak: the rows' handlers hold
/// what redraws them.
fn command_rows(
    group: &adw::PreferencesGroup,
    shown: &Rc<RefCell<Drawn>>,
    rows: &Rc<Rows>,
    open: Option<usize>,
) {
    let drawn = std::mem::take(&mut shown.borrow_mut().rows);
    let drawn: Vec<gtk::Widget> = drawn.iter().filter_map(|row| row.upgrade()).collect();
    let focus = take_focus(&drawn);
    for row in &drawn {
        group.remove(row);
    }
    shown.borrow_mut().from = drawn_from(&rows.config.borrow());
    // What the rows' buttons do: change the config, write it and draw the rows again.
    let redo: Rc<Redo> = Rc::new({
        let (group, shown, rows) = (group.downgrade(), shown.clone(), rows.clone());
        move |change, open| {
            rows.set(|c| change(&mut c.commands));
            if let Some(group) = group.upgrade() {
                command_rows(&group, &shown, &rows, open);
            }
        }
    });
    let count = rows.config.borrow().commands.len();
    for i in 0..count {
        let row = command_row(rows, shown, &redo, i);
        row.set_expanded(open == Some(i));
        group.add(&row);
        shown
            .borrow_mut()
            .rows
            .push(row.upcast_ref::<gtk::Widget>().downgrade());
    }
    let add = adw::ButtonRow::builder()
        .title("Add Command")
        .start_icon_name("list-add-symbolic")
        .build();
    add.connect_activated(move |_| {
        let new = CustomCommand {
            name: "New Command".to_string(),
            ..CustomCommand::default()
        };
        redo(&|commands| commands.push(new.clone()), Some(count));
    });
    group.add(&add);
    shown
        .borrow_mut()
        .rows
        .push(add.upcast_ref::<gtk::Widget>().downgrade());
    let drawn: Vec<gtk::Widget> = shown
        .borrow()
        .rows
        .iter()
        .filter_map(|r| r.upgrade())
        .collect();
    refocus(&drawn, focus);
}

/// Take the keyboard from `widgets` before they are taken out and say where among them it was,
/// `usize::MAX` for the last: the button adding a row, which stays last as rows come and go. Left
/// to GTK, the keyboard of a widget taken out went on to another row, the first of its list under
/// Xvfb, and the page scrolled to that row; left on a row's button, it kept the dialog following
/// that button until the row went, whose going took it back from the widget [`refocus`] gave it to.
fn take_focus(widgets: &[gtk::Widget]) -> Option<usize> {
    let root = widgets.first()?.root()?;
    let focus = root.focus()?;
    let at = widgets
        .iter()
        .position(|w| focus == *w || focus.is_ancestor(w))?;
    root.set_focus(gtk::Widget::NONE);
    Some(if at + 1 == widgets.len() {
        usize::MAX
    } else {
        at
    })
}

/// Give the keyboard to the widget at `at` among `widgets`, drawn in place of the ones
/// [`take_focus`] took it from, or to the last. The page is not scrolled to it, as it has no place
/// on the page until it is laid out.
fn refocus(widgets: &[gtk::Widget], at: Option<usize>) {
    let Some(widget) = at.and_then(|at| widgets.get(at).or(widgets.last())) else {
        return;
    };
    let viewport = widget
        .ancestor(gtk::Viewport::static_type())
        .and_downcast::<gtk::Viewport>();
    if let Some(viewport) = &viewport {
        viewport.set_scroll_to_focus(false);
    }
    widget.grab_focus();
    if let Some(viewport) = &viewport {
        viewport.set_scroll_to_focus(true);
    }
}

/// The command at `i`: its name and command line edited as typed, Run Sandboxed and Remove.
fn command_row(
    rows: &Rc<Rows>,
    shown: &Rc<RefCell<Drawn>>,
    redo: &Rc<Redo>,
    i: usize,
) -> adw::ExpanderRow {
    let config = &rows.config;
    let command = config.borrow().commands[i].clone();
    // Names and command lines are plain text, not Pango markup.
    let row = adw::ExpanderRow::builder()
        .title(&command.name)
        .subtitle(&command.run)
        .subtitle_lines(1)
        .use_markup(false)
        .build();
    type Field = fn(&mut CustomCommand) -> &mut String;
    let fields: [(&str, &str, Field); 2] = [
        ("Name", &command.name, |c| &mut c.name),
        ("Command", &command.run, |c| &mut c.run),
    ];
    for (title, value, field) in fields {
        let entry = adw::EntryRow::builder().title(title).text(value).build();
        // ponytail: written on every keystroke, as the vault's folder rows are.
        entry.connect_changed({
            let (rows, shown, row) = (rows.clone(), shown.clone(), row.downgrade());
            move |entry| {
                let text = entry.text().to_string();
                if let Some(row) = row.upgrade() {
                    match title {
                        "Name" => row.set_title(&text),
                        _ => row.set_subtitle(&text),
                    }
                }
                rows.set(|c| {
                    if let Some(command) = c.commands.get_mut(i) {
                        *field(command) = text;
                    }
                });
                shown.borrow_mut().from = drawn_from(&rows.config.borrow());
            }
        });
        row.add_row(&entry);
    }

    let sandbox = adw::SwitchRow::builder()
        .title("Run Sandboxed")
        .subtitle("Shown only the vault's agent folders")
        .active(command.sandbox)
        .build();
    sandbox.connect_active_notify({
        let (rows, shown) = (rows.clone(), shown.clone());
        move |switch| {
            let on = switch.is_active();
            rows.set(|c| {
                if let Some(command) = c.commands.get_mut(i) {
                    command.sandbox = on;
                }
            });
            shown.borrow_mut().from = drawn_from(&rows.config.borrow());
        }
    });
    row.add_row(&sandbox);

    let remove = adw::ButtonRow::builder().title("Remove Command").build();
    remove.add_css_class("destructive-action");
    remove.connect_activated({
        let redo = redo.clone();
        move |_| {
            redo(
                &|commands| {
                    if i < commands.len() {
                        commands.remove(i);
                    }
                },
                None,
            )
        }
    });
    row.add_row(&remove);
    row
}

// ------------------------------------------------------------------------------- this vault

fn vault_group(
    dialog: &adw::PreferencesDialog,
    rows: &Rc<Rows>,
    root: &Path,
    local: bool,
) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title("This Vault").build();
    group.add(&entry_row(
        rows,
        ("Templates Folder", None),
        root,
        |vault| &vault.templates_dir,
        |vault, text| vault.templates_dir = folder(text),
    ));
    group.add(&entry_row(
        rows,
        (
            "New Files Folder",
            Some("Leave empty to use the vault root"),
        ),
        root,
        |vault| &vault.new_file_dir,
        |vault, text| vault.new_file_dir = folder(text),
    ));
    // Kept as typed but for spaces at the ends: `/` is the vault root and `./` the note's folder.
    group.add(&entry_row(
        rows,
        ("Attachments Folder", Some("Folder for pasted and dropped images. Leave empty for the note's folder, or use ./name for a subfolder")),
        root,
        |vault| &vault.attachment_folder,
        |vault, text| vault.attachment_folder = text.trim().to_string(),
    ));
    // A remote vault's host reads its own config.toml, and this machine's chooser cannot browse
    // the host.
    if local {
        group.add(&agent_row(dialog, rows, root));
    }
    group
}

/// The folders an agent is kept to (`agent_dirs`): Limit Agents to Folders, the one way to the
/// whole vault when off, then while on a row a folder with a button taking it out, and a button
/// adding folders picked in the folder chooser. On with none listed, an agent sees nothing.
fn agent_row(dialog: &adw::PreferencesDialog, rows: &Rc<Rows>, root: &Path) -> adw::ExpanderRow {
    let row = adw::ExpanderRow::builder()
        .title("Agent Folders")
        .subtitle_lines(1)
        .build();
    let limit = adw::SwitchRow::builder()
        .title("Limit Agents to Folders")
        .build();
    row.add_row(&limit);
    let shown: Rc<RefCell<Vec<gtk::Widget>>> = Rc::default();
    let (dialog, root) = (dialog.downgrade(), root.to_path_buf());
    agent_folders(&row, &limit, &shown, rows, &root, &dialog);
    limit.connect_active_notify({
        let (rows, root) = (Rc::downgrade(rows), root.clone());
        move |limit| {
            let Some(rows) = rows.upgrade() else { return };
            let on = limit.is_active();
            if on != agent_dirs(&rows, &root).is_some() {
                set_agent_dirs(&rows, &root, on.then(Vec::new));
            }
        }
    });
    let weak = Rc::downgrade(rows);
    rows.follow(&row, move |row, _| {
        if let Some(rows) = weak.upgrade() {
            agent_folders(row, &limit, &shown, &rows, &root, &dialog);
        }
    });
    row
}

/// Set `row` from the config: its subtitle and `limit`, and while on, the rows in `shown`, a
/// row a folder, then Add Folders….
fn agent_folders(
    row: &adw::ExpanderRow,
    limit: &adw::SwitchRow,
    shown: &Rc<RefCell<Vec<gtk::Widget>>>,
    rows: &Rc<Rows>,
    root: &Path,
    dialog: &glib::WeakRef<adw::PreferencesDialog>,
) {
    let focus = take_focus(&shown.borrow());
    for old in shown.borrow_mut().drain(..) {
        row.remove(&old);
    }
    let dirs = agent_dirs(rows, root);
    row.set_subtitle(match dirs.as_deref() {
        None => "Off, an agent over MCP or in a sandboxed command sees the whole vault",
        Some([]) => "An agent over MCP or in a sandboxed command sees nothing of the vault",
        Some(_) => "An agent over MCP or in a sandboxed command sees only these folders",
    });
    limit.set_active(dirs.is_some());
    let Some(dirs) = dirs else { return };
    for dir in &dirs {
        let folder = adw::ActionRow::builder()
            .title(dir)
            .use_markup(false)
            .build();
        let remove = gtk::Button::builder()
            .icon_name("list-remove-symbolic")
            .tooltip_text("Remove")
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        remove.connect_clicked({
            let (rows, root, dir) = (Rc::downgrade(rows), root.to_path_buf(), dir.clone());
            move |_| {
                let Some(rows) = rows.upgrade() else { return };
                let mut dirs = agent_dirs(&rows, &root).unwrap_or_default();
                dirs.retain(|d| *d != dir);
                set_agent_dirs(&rows, &root, Some(dirs));
            }
        });
        folder.add_suffix(&remove);
        row.add_row(&folder);
        shown.borrow_mut().push(folder.upcast());
    }
    let add = adw::ButtonRow::builder()
        .title("Add Folders…")
        .start_icon_name("list-add-symbolic")
        .build();
    add.connect_activated({
        let (rows, root, dialog) = (Rc::downgrade(rows), root.to_path_buf(), dialog.clone());
        move |_| {
            let (Some(rows), Some(dialog)) = (rows.upgrade(), dialog.upgrade()) else {
                return;
            };
            pick_agent_folders(&dialog, &rows, &root);
        }
    });
    row.add_row(&add);
    shown.borrow_mut().push(add.upcast());
    refocus(&shown.borrow(), focus);
}

/// Add the folders picked in the folder chooser, opened at the vault root, to the agent's, and
/// say so of one outside the vault.
fn pick_agent_folders(dialog: &adw::PreferencesDialog, rows: &Rc<Rows>, root: &Path) {
    let chooser = gtk::FileDialog::builder()
        .title("Add Agent Folders")
        .initial_folder(&gio::File::for_path(root))
        .build();
    let window = dialog.root().and_downcast::<gtk::Window>();
    let (rows, root, dialog) = (Rc::downgrade(rows), root.to_path_buf(), dialog.downgrade());
    chooser.select_multiple_folders(window.as_ref(), gio::Cancellable::NONE, move |picked| {
        let (Ok(picked), Some(rows)) = (picked, rows.upgrade()) else {
            return;
        };
        let mut dirs = agent_dirs(&rows, &root).unwrap_or_default();
        let mut outside = None;
        let paths = picked
            .iter::<gio::File>()
            .flatten()
            .filter_map(|f| f.path());
        for path in paths {
            match vault_folder(&root, &path) {
                Some(rel) if !dirs.contains(&rel) => dirs.push(rel),
                Some(_) => {}
                None => outside = Some(path),
            }
        }
        dirs.sort();
        set_agent_dirs(&rows, &root, Some(dirs));
        if let (Some(dialog), Some(path)) = (dialog.upgrade(), outside) {
            let says = format!("{} is not a folder inside this vault", path.display());
            dialog.add_toast(adw::Toast::new(&says));
        }
    });
}

/// The vault's agent folders, `None` for no limit.
fn agent_dirs(rows: &Rows, root: &Path) -> Option<Vec<String>> {
    rows.config.borrow().vault(root).agent_dirs
}

/// Write the vault's agent folders, `None` lifting the limit and an empty list showing nothing.
fn set_agent_dirs(rows: &Rows, root: &Path, dirs: Option<Vec<String>>) {
    rows.set(|cfg| {
        let mut vault = cfg.vault(root);
        vault.agent_dirs = dirs;
        cfg.set_vault(root, vault);
    });
    rows.refresh();
}

/// `picked` as a folder of the vault at `root`, relative to it, where a symlink takes it
/// included; `None` for the root itself or a place outside it.
fn vault_folder(root: &Path, picked: &Path) -> Option<String> {
    let real = picked.canonicalize().ok()?;
    let rel = real.strip_prefix(root.canonicalize().ok()?).ok()?;
    let rel = rel.to_str()?;
    (!rel.is_empty() && real.is_dir()).then(|| rel.to_string())
}

// ---------------------------------------------------------------------------- restore defaults

/// Confirm resetting settings because it changes values beyond those shown; name preserved settings.
fn reset_group(dialog: &adw::PreferencesDialog, rows: &Rc<Rows>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::new();
    let row = adw::ButtonRow::builder().title("Restore Defaults").build();
    row.add_css_class("destructive-action");
    row.connect_activated({
        let rows = rows.clone();
        // Weak: this closure hangs off a row inside the dialog, and a strong handle back to it is
        // the cycle that would keep the dialog alive past its window. Nothing here holds the
        // window either: the window holds the dialog.
        let dialog = dialog.downgrade();
        move |_| {
            let Some(dialog) = dialog.upgrade() else {
                return;
            };
            let rows = rows.clone();
            crate::dialogs::confirm(
                &dialog,
                "Restore Default Preferences?",
                "Reset appearance, editor settings, vault folders and shortcuts. \
                 Recent vaults, custom commands and agent folders are kept.",
                "Restore",
                true,
                move || {
                    rows.set(|cfg| {
                        let keep = std::mem::take(&mut cfg.recent_vaults);
                        let commands = std::mem::take(&mut cfg.commands);
                        // A reset must not widen what an agent sees.
                        let vaults = std::mem::take(&mut cfg.vaults)
                            .into_iter()
                            .filter(|(_, v)| v.agent_dirs.is_some())
                            .map(|(root, v)| {
                                let agent_dirs = v.agent_dirs;
                                (
                                    root,
                                    VaultConfig {
                                        agent_dirs,
                                        ..VaultConfig::default()
                                    },
                                )
                            })
                            .collect();
                        *cfg = Config {
                            recent_vaults: keep,
                            commands,
                            vaults,
                            ..Config::default()
                        };
                    });
                    rows.refresh();
                },
            );
        }
    });
    group.add(&row);
    group
}

/// Bind an entry to the vault's config: `get` reads its value and `set` writes what is typed,
/// preserving typed text and caret position.
fn entry_row(
    rows: &Rc<Rows>,
    (title, tooltip): (&str, Option<&str>),
    root: &Path,
    get: fn(&VaultConfig) -> &String,
    set: fn(&mut VaultConfig, &str),
) -> adw::EntryRow {
    let vault = rows.config.borrow().vault(root);
    let row = adw::EntryRow::builder()
        .title(title)
        .text(get(&vault))
        .build();
    row.set_tooltip_text(tooltip);

    let root = root.to_path_buf();
    // ponytail: writes and saves on every keystroke. The file is about a kilobyte and this is a
    // dialog, so a debounce timer per row would cost more than it saves; add one if typing here
    // ever stutters on a slow disk.
    row.connect_changed({
        let (rows, root) = (rows.clone(), root.clone());
        move |r| {
            let text = r.text().to_string();
            rows.set(|cfg| {
                let mut vault = cfg.vault(&root);
                set(&mut vault, &text);
                cfg.set_vault(&root, vault);
            });
        }
    });
    // Set only where what the row says no longer comes to the config's value, so a folder typed
    // as `/Daily/` stays as typed.
    rows.follow(&row, move |row, c| {
        let vault = c.vault(&root);
        let mut typed = vault.clone();
        set(&mut typed, &row.text());
        if typed != vault {
            row.set_text(get(&vault));
        }
    });
    row
}

/// Trim whitespace and surrounding `/` to keep folder settings vault-relative.
fn folder(text: &str) -> String {
    text.trim().trim_matches('/').trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_theme_has_a_row_to_pick_it_with() {
        for (theme, _) in THEMES {
            assert_eq!(THEMES[index_of(theme) as usize].0, theme);
        }
    }

    #[test]
    fn every_focus_mode_has_a_row_to_pick_it_with() {
        for (mode, _, _) in FOCUS_MODES {
            assert_eq!(FOCUS_MODES[focus_index(mode) as usize].0, mode);
        }
    }

    #[test]
    fn folder_entries_are_vault_relative_and_trimmed() {
        assert_eq!(folder("/Daily/"), "Daily");
        assert_eq!(folder("  Daily Notes  "), "Daily Notes");
        assert_eq!(folder("/ Templates/Daily "), "Templates/Daily");
        assert_eq!(folder(""), "");
        assert_eq!(folder("   "), "");
    }

    #[test]
    fn an_agent_folder_is_a_real_folder_inside_the_vault() {
        let tmp = std::env::temp_dir().join(format!("accent-agent-{}", std::process::id()));
        std::fs::create_dir_all(tmp.join("v/A/b")).unwrap();
        std::fs::create_dir_all(tmp.join("out")).unwrap();
        std::os::unix::fs::symlink(tmp.join("v/A"), tmp.join("v/L")).unwrap();
        let root = tmp.join("v");
        let picked = [
            vault_folder(&root, &root.join("A/b")),
            vault_folder(&root, &root.join("L")),
            vault_folder(&root, &root),
            vault_folder(&root, &tmp.join("out")),
        ];
        std::fs::remove_dir_all(&tmp).unwrap();
        assert_eq!(picked, [Some("A/b".into()), Some("A".into()), None, None]);
    }
}

//! System, Light, Dark and Solarized colour schemes.
//!
//! Libadwaita supplies the first three. Solarized overrides its CSS variables at application
//! priority, recolouring surfaces and text while allowing user CSS to win. GNOME still
//! supplies accents, shades and borders, preserving the one-accent rule and system accents.

use accent_core::config::{RecolourConfig, Theme};
pub use accent_core::recolour::Page;
use gtk::gdk;
use std::cell::{Cell, RefCell};

/// Ethan Schoonover's Solarized light and dark bases: flat background, raised background and text.
/// Flat surfaces use base3/base03; floating surfaces use base2/base02.
const LIGHT_BASE: &str = "#fdf6e3";
const LIGHT_RAISED: &str = "#eee8d5";
const LIGHT_TEXT: &str = "#657b83";
const DARK_BASE: &str = "#002b36";
const DARK_RAISED: &str = "#073642";
const DARK_TEXT: &str = "#839496";

/// libadwaita's own `--view-bg-color`, spelled out because GTK has no call that reads a CSS
/// variable's value.
const VIEW_LIGHT: &str = "#ffffff";
const VIEW_DARK: &str = "#1d1d20";

/// The text colour libadwaita's dark scheme puts on `VIEW_DARK`. Only the PDF renderer needs it
/// spelled out: every widget gets it from `--view-fg-color`, but a rendered page is pixels.
const VIEW_DARK_TEXT: &str = "#ebebeb";

/// Precomposite libadwaita's translucent Light text colour over white.
/// VTE discards alpha, so passing raw RGB would make terminal text darker than other widgets.
const VIEW_LIGHT_TEXT: &str = "#333338";

/// A diagnostic's gutter icon, an error's and a warning's: each theme's red and yellow in the form
/// libadwaita gives a colour standing on the page, its OKLab lightness at most 0.5 on a light one
/// and at least 0.85 on a dark one. Under Adwaita that is libadwaita's own `--error-color` and
/// `--warning-color`; under Solarized it is made from its red and yellow, whose yellow is 2.3:1 on
/// the paused line's light wash as it stands.
const ERROR_WARNING_LIGHT: [&str; 2] = ["#c30000", "#905400"];
const ERROR_WARNING_DARK: [&str; 2] = ["#ff938c", "#ffc252"];
const SOLARIZED_ERROR_WARNING_LIGHT: [&str; 2] = ["#bd000f", "#855b00"];
const SOLARIZED_ERROR_WARNING_DARK: [&str; 2] = ["#ff8f81", "#f5c75d"];

/// Sixteen ANSI colours in standard order, followed by their bright variants.
///
/// Ayu by Ivan Demchenko (MIT), from `mbadolato/iTerm2-Color-Schemes` (MIT). VTE's default blue
/// has only 1.41:1 contrast on `VIEW_DARK`, so the terminal needs a designed palette.
const AYU_DARK_ANSI: [&str; 16] = [
    "#11151c", "#ea6c73", "#7fd962", "#f9af4f", "#53bdfa", "#cda1fa", "#90e1c6", "#c7c7c7",
    "#686868", "#f07178", "#aad94c", "#ffb454", "#59c2ff", "#d2a6ff", "#95e6cb", "#ffffff",
];
/// Ayu Light, same source.
const AYU_LIGHT_ANSI: [&str; 16] = [
    "#000000", "#ea6c6d", "#6cbf43", "#eca944", "#3199e1", "#9e75c7", "#46ba94", "#bababa",
    "#686868", "#f07171", "#86b300", "#f2ae49", "#399ee6", "#a37acc", "#4cbf99", "#d1d1d1",
];
/// Solarized ANSI palette shared by light and dark bases; background determines which end reads as foreground.
const SOLARIZED_ANSI: [&str; 16] = [
    "#073642", "#dc322f", "#859900", "#b58900", "#268bd2", "#d33682", "#2aa198", "#eee8d5",
    "#002b36", "#cb4b16", "#586e75", "#657b83", "#839496", "#6c71c4", "#93a1a1", "#fdf6e3",
];

/// Surfaces that take the flat background: the window and everything painted on it.
const FLAT: [&str; 5] = [
    "window",
    "view",
    "headerbar",
    "sidebar",
    "secondary-sidebar",
];
/// The bars that dim when the window loses focus; kept on the same colour, so nothing bands.
const BACKDROP: [&str; 3] = ["headerbar", "sidebar", "secondary-sidebar"];
/// Surfaces that float above the window and are a shade apart from it.
const RAISED: [&str; 4] = ["popover", "dialog", "card", "thumbnail"];

thread_local! {
    /// The Solarized provider and whether it holds the dark half, so the next `apply` can leave
    /// it be or take it off the display again.
    static PROVIDER: RefCell<Option<(gtk::CssProvider, bool)>> = const { RefCell::new(None) };
    /// What the user picked, for `refresh` and for the two lookups below.
    static CHOICE: Cell<Theme> = const { Cell::new(Theme::System) };
    /// Which kinds of file the theme recolours unasked, as Preferences says ([`onto`]).
    static RECOLOUR: Cell<RecolourConfig> = const {
        Cell::new(RecolourConfig {
            images: true,
            pdfs: true,
            diagrams: true,
        })
    };
}

/// Apply libadwaita's colour scheme and Solarized variables when selected.
///
/// Swap providers only when the theme half changes: replacing one restyles every widget
/// in every window, and each window asks on construction and theme notifications.
pub fn apply(theme: Theme) {
    CHOICE.set(theme);
    adw::StyleManager::default().set_color_scheme(match theme {
        Theme::Light => adw::ColorScheme::ForceLight,
        Theme::Dark => adw::ColorScheme::ForceDark,
        // Solarized has a light and a dark half and follows the system between them, exactly as
        // the plain system theme does.
        Theme::System | Theme::Solarized => adw::ColorScheme::Default,
    });
    let Some(display) = gdk::Display::default() else {
        return;
    };
    let wanted = (theme == Theme::Solarized).then(is_dark);
    PROVIDER.with_borrow_mut(|slot| {
        if slot.as_ref().map(|(_, dark)| *dark) == wanted {
            return;
        }
        if let Some((old, _)) = slot.take() {
            gtk::style_context_remove_provider_for_display(&display, &old);
        }
        let Some(dark) = wanted else {
            return;
        };
        let provider = gtk::CssProvider::new();
        provider.load_from_string(&css(dark));
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        *slot = Some((provider, dark));
    });
}

/// Switch Solarized palette halves after system light/dark changes; other schemes need no action.
pub fn refresh() {
    apply(CHOICE.get());
}

fn is_dark() -> bool {
    adw::StyleManager::default().is_dark()
}

/// Whether Solarized is active, selecting its dim-text contrast floor in highlight::dim.
pub fn solarized() -> bool {
    CHOICE.get() == Theme::Solarized
}

/// The colour behind a view's text, the literal the rest of the window resolves to: for what blends
/// with it or paints it itself (a note's page, a fade, the terminal).
pub fn view_bg(dark: bool) -> &'static str {
    match (CHOICE.get(), dark) {
        (Theme::Solarized, true) => DARK_BASE,
        (Theme::Solarized, false) => LIGHT_BASE,
        (_, true) => VIEW_DARK,
        (_, false) => VIEW_LIGHT,
    }
}

/// Resolve theme foreground for VTE, whose legacy named colour bypasses Solarized CSS variables.
/// Pair with view_bg so foreground and background change together.
pub fn view_fg(dark: bool) -> &'static str {
    match (CHOICE.get(), dark) {
        (Theme::Solarized, true) => DARK_TEXT,
        (Theme::Solarized, false) => LIGHT_TEXT,
        (_, true) => VIEW_DARK_TEXT,
        (_, false) => VIEW_LIGHT_TEXT,
    }
}

/// White paper and opaque precomposited ink for print/export, independent of screen theme.
pub fn paper() -> (&'static str, gdk::RGBA) {
    (VIEW_LIGHT, rgba(rgb(VIEW_LIGHT_TEXT), 1.0))
}

/// The style scheme code is coloured in on [`paper`]: Light's, whatever the theme.
pub fn paper_scheme() -> &'static str {
    "accent-Adwaita"
}

/// The sixteen ANSI colours on [`paper`]: the light terminal's, whatever the theme, as Solarized's
/// are not for white paper.
pub fn paper_palette() -> &'static [&'static str; 16] {
    &AYU_LIGHT_ANSI
}

/// The colours of an error's and a warning's gutter icon on that half of the theme.
pub fn error_warning(dark: bool) -> [gdk::RGBA; 2] {
    let pair = match (CHOICE.get(), dark) {
        (Theme::Solarized, true) => SOLARIZED_ERROR_WARNING_DARK,
        (Theme::Solarized, false) => SOLARIZED_ERROR_WARNING_LIGHT,
        (_, true) => ERROR_WARNING_DARK,
        (_, false) => ERROR_WARNING_LIGHT,
    };
    pair.map(|hex| rgba(rgb(hex), 1.0))
}

/// The sixteen ANSI colours for that theme.
pub fn terminal_palette(dark: bool) -> &'static [&'static str; 16] {
    match (CHOICE.get(), dark) {
        (Theme::Solarized, _) => &SOLARIZED_ANSI,
        (_, true) => &AYU_DARK_ANSI,
        (_, false) => &AYU_LIGHT_ANSI,
    }
}

/// Return paper and ink for PDF or document-image recolouring, or `None` to preserve the file.
///
/// Light leaves author-defined pages unchanged. Other themes remap pages to their surfaces,
/// including Solarized's cream paper.
pub fn page_colours(dark: bool) -> Option<Page> {
    match (CHOICE.get(), dark) {
        (Theme::Solarized, true) => Some((rgb(DARK_BASE), rgb(DARK_TEXT))),
        (Theme::Solarized, false) => Some((rgb(LIGHT_BASE), rgb(LIGHT_TEXT))),
        (_, true) => Some((rgb(VIEW_DARK), rgb(VIEW_DARK_TEXT))),
        (_, false) => None,
    }
}

/// Put Preferences' recolouring switches in force.
pub fn set_recolour(kinds: RecolourConfig) {
    RECOLOUR.set(kinds);
}

/// Which kinds of file the theme recolours unasked.
pub fn recolour() -> RecolourConfig {
    RECOLOUR.get()
}

/// Choose recolouring paper for `auto` and `inverted`, or `None` to preserve the file.
/// Use accent_core::recolour::onto; image loading shares the same theme halves.
pub fn onto(auto: bool, inverted: bool) -> Option<Page> {
    let dark = is_dark();
    accent_core::recolour::onto(auto, inverted, page_colours(dark), page_colours(!dark))
}

/// Opacity for PDF overlays: highlights, selection, search, adjusted strokes and page borders.
///
/// Keep alpha values with colour definitions in `theme.rs` to follow DESIGN.md's colour rule.
pub const HIGHLIGHT_ALPHA: f32 = 0.2;
pub const SELECTION_ALPHA: f32 = 0.35;
pub const MARK_ALPHA: f32 = 0.3;
pub const CURRENT_MARK_ALPHA: f32 = 0.6;
pub const GHOST_ALPHA: f32 = 0.6;
pub const PAGE_EDGE_ALPHA: f32 = 0.15;
/// A form field a reader can fill in, as pdf.js tints one (13 %), and the ring round the one the
/// keyboard is on, as libadwaita's focus ring is.
pub const FIELD_ALPHA: f32 = 0.13;
pub const FOCUS_ALPHA: f32 = 0.5;
/// A diagram's grid over its paper, in the ink that reads on it: draw.io's `#e6e6e6` on white.
pub const GRID_ALPHA: f32 = 0.1;
/// The graph's links against the foreground, and what lies outside the lit node's neighbourhood;
/// a text file's or a tag's node, a ghost's name and the lit node's links; a ghost's ring (user
/// decision 2026-11-21).
pub const GRAPH_EDGE_ALPHA: f32 = 0.2;
pub const GRAPH_DIM_ALPHA: f32 = 0.35;
/// What lies outside the neighbourhood of the file in front while the pointer lights no node,
/// dimmed less than the pointer dims it (user decision 2026-11-22).
pub const GRAPH_FRONT_DIM_ALPHA: f32 = 0.6;
pub const GRAPH_FAINT_ALPHA: f32 = 0.6;
pub const GRAPH_RING_ALPHA: f32 = 0.4;
/// The backdrop of the canvas's colour behind a graph's name (user decision 2026-11-22).
pub const GRAPH_BACKDROP_ALPHA: f32 = 0.7;

/// Selection opacity matching libadwaita: 30 % accent while focused, 10 % foreground otherwise.
/// Custom secondary selections match GTK's primary selection.
pub const TEXT_SELECTION_ALPHA: f32 = 0.3;
pub const UNFOCUSED_SELECTION_ALPHA: f32 = 0.1;

/// How much of the page a highlighter lets through. It also multiplies rather than covers, so
/// this is about how strong the colour is, not about whether the text survives.
pub const HIGHLIGHTER_ALPHA: f32 = 0.4;

/// Minimap normal/dim/accent word opacities and idle/hovered-or-dragged band opacities.
pub const MAP_INK_ALPHA: f32 = 0.45;
pub const MAP_DIM_ALPHA: f32 = 0.2;
pub const MAP_ACCENT_ALPHA: f32 = 0.8;
pub const MAP_BAND_ALPHA: f32 = 0.12;
pub const MAP_BAND_HOVER_ALPHA: f32 = 0.16;

/// Override incoming-conflict tints for Solarized Light, or use derived foreground tints.
///
/// The derived blue becomes grey on cream paper. Solarized's stronger blue preserves
/// readable ink: 3.3:1 on the side and 3.0:1 on its marker line.
pub fn incoming_on(page: gdk::RGBA) -> Option<(gdk::RGBA, gdk::RGBA)> {
    let blue = rgb(SOLARIZED_ANSI[4]);
    (rgb_of(page) == rgb(LIGHT_BASE)).then(|| (rgba(blue, 0.2), rgba(blue, 0.27)))
}

/// A colour written down as bytes, painted at `alpha`. The one place a byte becomes a channel.
pub fn rgba(rgb: [u8; 3], alpha: f32) -> gdk::RGBA {
    let channel = |v: u8| f32::from(v) / 255.0;
    gdk::RGBA::new(channel(rgb[0]), channel(rgb[1]), channel(rgb[2]), alpha)
}

/// `recolour::colour_matrix`'s rows of five as GSK's matrix and offset. GSK multiplies the
/// unpremultiplied pixel as a row vector by the matrix, so its row `j` holds what channel `j`
/// adds to each output.
pub fn gsk_matrix(m: &[f32; 20]) -> ([f32; 16], [f32; 4]) {
    let mut matrix = [0.0; 16];
    for i in 0..4 {
        for j in 0..4 {
            matrix[j * 4 + i] = m[i * 5 + j];
        }
    }
    (matrix, [m[4], m[9], m[14], m[19]])
}

/// The same colour at another alpha, which is what every overlay above is.
pub fn at(colour: gdk::RGBA, alpha: f32) -> gdk::RGBA {
    gdk::RGBA::new(colour.red(), colour.green(), colour.blue(), alpha)
}

/// `colour` laid over the opaque `page`, as the one opaque colour the eye gets there.
pub fn over(colour: gdk::RGBA, page: gdk::RGBA) -> gdk::RGBA {
    let a = colour.alpha();
    let mix = |c: f32, p: f32| a * c + (1.0 - a) * p;
    gdk::RGBA::new(
        mix(colour.red(), page.red()),
        mix(colour.green(), page.green()),
        mix(colour.blue(), page.blue()),
        1.0,
    )
}

/// The system accent, for painting with. [`accent_rgb`] is the same colour on its way into a
/// file.
pub fn accent() -> gdk::RGBA {
    adw::StyleManager::default().accent_color_rgba()
}

/// Resolve system accent bytes for PDF highlight `/C` values and ink strokes.
///
/// File content cannot read CSS variables, so theme colour resolution happens here before
/// serialisation.
pub fn accent_rgb() -> [u8; 3] {
    rgb_of(accent())
}

/// A colour on screen as bytes, on its way into a file: the way back from [`rgba`].
pub fn rgb_of(c: gdk::RGBA) -> [u8; 3] {
    [byte(c.red()), byte(c.green()), byte(c.blue())]
}

/// Six ink choices: dynamic system accent (`None`), four CSV-wheel hues and black.
/// Resolve accent when writing strokes so selected tools follow system changes.
pub fn swatches() -> [Option<[u8; 3]>; 6] {
    let c = accent();
    let hsv = gtk::rgb_to_hsv(c.red(), c.green(), c.blue());
    let hue = |column: usize| {
        let (h, s, v) = crate::highlight::rotate(hsv, column);
        let (r, g, b) = gtk::hsv_to_rgb(h, s, v);
        Some([byte(r), byte(g), byte(b)])
    };
    [None, hue(1), hue(2), hue(3), hue(4), Some(rgb("#000000"))]
}

fn byte(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// One of this module's own `#rrggbb` constants as bytes. Nothing else parses colours: this file
/// is the only one allowed to write them down (DESIGN.md, Colour).
fn rgb(hex: &str) -> [u8; 3] {
    let byte = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).unwrap_or(0);
    [byte(1), byte(3), byte(5)]
}

/// Select GtkSourceView scheme, explicitly naming shipped Solarized variants.
/// The widget reads scheme backgrounds rather than GTK CSS.
///
/// Each is ours (`data/styles`), GtkSourceView's own with its draw-spaces style emptied: an
/// annotation without a severity, a debugged program's inline values, is drawn in that colour,
/// faint in all but Solarized's dark half, and without it in the view's foreground at half alpha,
/// VS Code's inline-value colour. Nothing of ours draws spaces.
pub fn scheme_id(dark: bool) -> &'static str {
    match (CHOICE.get(), dark) {
        (Theme::Solarized, true) => "accent-solarized-dark",
        (Theme::Solarized, false) => "accent-solarized-light",
        (_, true) => "accent-Adwaita-dark",
        (_, false) => "accent-Adwaita",
    }
}

/// The Solarized variable block. Only backgrounds and their foregrounds: accent, shade and border
/// variables are left to GNOME.
fn css(dark: bool) -> String {
    let (base, raised, text) = match dark {
        true => (DARK_BASE, DARK_RAISED, DARK_TEXT),
        false => (LIGHT_BASE, LIGHT_RAISED, LIGHT_TEXT),
    };
    let mut out = String::from(":root {");
    for name in FLAT {
        out.push_str(&format!(
            " --{name}-bg-color: {base}; --{name}-fg-color: {text};"
        ));
    }
    for name in BACKDROP {
        out.push_str(&format!(" --{name}-backdrop-color: {base};"));
    }
    for name in RAISED {
        out.push_str(&format!(
            " --{name}-bg-color: {raised}; --{name}-fg-color: {text};"
        ));
    }
    out.push_str(" }");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solarized_css_paints_the_window_and_the_surfaces_above_it() {
        let light = css(false);
        assert!(light.contains("--window-bg-color: #fdf6e3;"), "{light}");
        assert!(light.contains("--view-bg-color: #fdf6e3;"), "{light}");
        assert!(light.contains("--popover-bg-color: #eee8d5;"), "{light}");
        assert!(light.contains("--window-fg-color: #657b83;"), "{light}");

        let dark = css(true);
        assert!(dark.contains("--window-bg-color: #002b36;"), "{dark}");
        assert!(dark.contains("--popover-bg-color: #073642;"), "{dark}");
    }

    /// Verify terminal foreground and background change together even when legacy CSS misses Solarized.
    #[test]
    fn terminal_foreground_follows_the_theme() {
        CHOICE.set(Theme::Solarized);
        assert_eq!(view_fg(true), DARK_TEXT);
        assert_eq!(view_fg(false), LIGHT_TEXT);
        CHOICE.set(Theme::System);
        assert_eq!(view_fg(true), VIEW_DARK_TEXT);
        assert_eq!(view_fg(false), VIEW_LIGHT_TEXT);
    }

    /// WCAG 2.1 relative luminance, for the one assertion that has to be a number.
    fn contrast(a: &str, b: &str) -> f64 {
        let luminance = |hex: &str| {
            let channel = |v: f64| match v <= 0.03928 {
                true => v / 12.92,
                false => ((v + 0.055) / 1.055).powf(2.4),
            };
            let [r, g, b] = rgb(hex).map(|c| channel(f64::from(c) / 255.0));
            0.2126 * r + 0.7152 * g + 0.0722 * b
        };
        let (x, y) = (luminance(a), luminance(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    /// Guard dark terminal readability, where VTE default blue has 1.41:1 contrast.
    /// Preserve author palettes for Ayu Light and Solarized, whose values intentionally fall below 3:1.
    #[test]
    fn the_dark_palette_is_readable_on_its_background() {
        for (i, colour) in AYU_DARK_ANSI.iter().enumerate() {
            // 0 and 8 are the background-adjacent and dim slots by convention.
            if i == 0 || i == 8 {
                continue;
            }
            let ratio = contrast(colour, VIEW_DARK);
            assert!(
                ratio >= 3.0,
                "ANSI {i} {colour} is {ratio:.2}:1 on {VIEW_DARK}"
            );
        }
        assert!(contrast("#0000c0", VIEW_DARK) < 3.0);
    }

    /// Solarized's light page alone has a blue of its own for a conflict's incoming side, and its
    /// ink keeps 3:1 on both tints, laid over the page.
    #[test]
    fn only_solarized_light_has_its_own_incoming_blue() {
        let page = |hex| rgba(rgb(hex), 1.0);
        for other in [VIEW_LIGHT, VIEW_DARK, DARK_BASE] {
            assert!(incoming_on(page(other)).is_none(), "{other}");
        }
        let cream = page(LIGHT_BASE);
        let (side, line) = incoming_on(cream).expect("Solarized light");
        for tint in [side, line] {
            let laid = |t: f32, p: f32| t * tint.alpha() + p * (1.0 - tint.alpha());
            let [r, g, b] = rgb_of(gdk::RGBA::new(
                laid(tint.red(), cream.red()),
                laid(tint.green(), cream.green()),
                laid(tint.blue(), cream.blue()),
                1.0,
            ));
            let ratio = contrast(LIGHT_TEXT, &format!("#{r:02x}{g:02x}{b:02x}"));
            assert!(ratio >= 3.0, "{ratio:.2}:1 at {}", tint.alpha());
        }
    }

    /// A diagnostic's icon keeps 3:1 on its page and on the paused line's amber wash over it.
    #[test]
    fn error_and_warning_icons_read_on_the_page_and_the_paused_line() {
        use crate::diff::{CHANGE_ALPHA, WARNING_HUE, tint};
        for (pair, page, text) in [
            (ERROR_WARNING_LIGHT, VIEW_LIGHT, VIEW_LIGHT_TEXT),
            (ERROR_WARNING_DARK, VIEW_DARK, VIEW_DARK_TEXT),
            (SOLARIZED_ERROR_WARNING_LIGHT, LIGHT_BASE, LIGHT_TEXT),
            (SOLARIZED_ERROR_WARNING_DARK, DARK_BASE, DARK_TEXT),
        ] {
            let wash = tint(WARNING_HUE, rgba(rgb(text), 1.0), CHANGE_ALPHA);
            let [r, g, b] = rgb_of(over(wash, rgba(rgb(page), 1.0)));
            let paused = format!("#{r:02x}{g:02x}{b:02x}");
            for colour in pair {
                for behind in [page, &paused] {
                    let ratio = contrast(colour, behind);
                    assert!(ratio >= 3.0, "{colour} is {ratio:.2}:1 on {behind}");
                }
            }
        }
    }

    #[test]
    fn every_palette_is_sixteen_well_formed_colours() {
        for palette in [AYU_DARK_ANSI, AYU_LIGHT_ANSI, SOLARIZED_ANSI] {
            for colour in palette {
                assert_eq!(colour.len(), 7, "{colour}");
                assert!(colour.starts_with('#'), "{colour}");
                assert!(
                    colour[1..].chars().all(|c| c.is_ascii_hexdigit()),
                    "{colour}"
                );
            }
        }
    }

    /// DESIGN.md's one-accent rule: nothing here may redefine the system accent.
    #[test]
    fn solarized_css_leaves_the_accent_alone() {
        for dark in [false, true] {
            assert!(!css(dark).contains("--accent"));
        }
    }
}

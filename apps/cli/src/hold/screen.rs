//! Capture shell output with `vt100::Parser` and replay history, screen, cursor, input modes
//! and focus and colour scheme reports on attach. Scroll margins, character sets, cursor shape, and OSC 7
//! working directory are not restored; full-screen programs are asked to redraw. Soft wraps
//! return as hard wraps.

/// History lines per shell, matching VTE scrollback. At 120 columns, a full history uses about
/// 38 MB.
pub const SCROLLBACK: usize = 10_000;

/// The most of a shell's output kept across a restart ([`kept`]); past it the oldest lines go.
pub const KEPT_MAX: usize = 4 << 20;

/// What a replay restores beside vt100's screen: the window title the shell last set (OSC 0 or
/// 2), and the reports a program asked for that vt100 does not model.
#[derive(Default)]
pub struct Kept {
    pub title: Vec<u8>,
    /// DEC mode 1004: focus gained and lost, as `CSI I` and `CSI O`.
    pub focus_reports: bool,
    /// DEC mode 2031: colour scheme changes, as `CSI ? 997 ; 1|2 n`.
    pub scheme_reports: bool,
}

impl vt100::Callbacks for Kept {
    fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) {
        self.title = title.to_vec();
    }

    fn unhandled_csi(
        &mut self,
        _: &mut vt100::Screen,
        i1: Option<u8>,
        _: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        if i1 != Some(b'?') || !matches!(c, 'h' | 'l') {
            return;
        }
        for param in params {
            match param {
                [1004] => self.focus_reports = c == 'h',
                [2031] => self.scheme_reports = c == 'h',
                _ => {}
            }
        }
    }
}

pub type Parser = vt100::Parser<Kept>;

pub fn parser(rows: u16, cols: u16) -> Parser {
    Parser::new_with_callbacks(rows, cols, SCROLLBACK, Kept::default())
}

/// On shrink, move rows above the cursor into history and keep the cursor with its text.
/// Resize the hidden shell screen too. `rows` and `cols` must be nonzero.
pub fn resize(p: &mut Parser, rows: u16, cols: u16) {
    // `?47` switches grids without clearing either, which `?1049` would do.
    // ponytail: here and in `replay`, sequences of ours go through the shell's own parser, so one
    // the shell's output left half-written at that moment is garbled (rare: a read ending inside
    // an escape). A fix needs vt100 to expose its grid switch or its parser state.
    let alt = p.screen().alternate_screen();
    if alt {
        p.process(b"\x1b[?47l");
    }
    let (row, _) = p.screen().cursor_position();
    if row >= rows {
        let n = row + 1 - rows;
        p.process(format!("\x1b[{n}S\x1b[{n}A").as_bytes());
    }
    if alt {
        p.process(b"\x1b[?47h");
    }
    p.screen_mut().set_size(rows, cols);
}

/// The bytes that turn an empty terminal of the parser's size into the shell's: the history,
/// then the screen, and with a full-screen program running, the shell's screen hidden behind
/// the program's, so that quitting it shows what was there before. `program` says a program, not
/// the shell itself, runs in the foreground.
pub fn replay(p: &mut Parser, program: bool) -> Vec<u8> {
    let alt = p.screen().alternate_screen();
    let mut out = Vec::new();
    if alt {
        p.process(b"\x1b[?47l");
    }
    history(p, &mut out);
    if alt {
        out.extend(p.screen().contents_formatted());
        out.extend(b"\x1b[?1049h");
        p.process(b"\x1b[?47h");
    }
    out.extend(p.screen().state_formatted());
    let kept = p.callbacks();
    if !kept.title.is_empty() {
        out.extend(b"\x1b]2;");
        out.extend(&kept.title);
        out.push(b'\x07');
    }
    // The terminal attached now has both modes off.
    if kept.focus_reports {
        out.extend(b"\x1b[?1004h");
    }
    if kept.scheme_reports {
        out.extend(b"\x1b[?2031h");
        // Its scheme may have changed meanwhile: asked, it reports the one it has, as on a
        // change. A bare shell left with the mode on would get the report typed at its prompt.
        if program {
            out.extend(b"\x1b[?996n");
        }
    }
    out
}

/// Replay shell history oldest first, then add newlines to move it fully into terminal history
/// before painting a blank screen.
fn history(p: &mut Parser, out: &mut Vec<u8>) {
    history_lines(p, out);
    out.extend(b"\n".repeat(usize::from(p.screen().size().0) - 1));
}

/// Shell history oldest first, a line each with attributes reset after it, read from vt100's
/// scrollback in pages.
fn history_lines(p: &mut Parser, out: &mut Vec<u8>) {
    let screen = p.screen_mut();
    let rows = usize::from(screen.size().0);
    screen.set_scrollback(usize::MAX);
    let mut back = screen.scrollback();
    while back > 0 {
        screen.set_scrollback(back);
        for line in screen.rows_formatted(0, u16::MAX).take(back.min(rows)) {
            out.extend(line);
            out.extend(b"\x1b[m\r\n");
        }
        back = back.saturating_sub(rows);
    }
    screen.set_scrollback(0);
}

/// The shell's output as it is kept across a restart: the history, then the shell's own screen
/// down to its last line of text, the one a full-screen program hides included, each line with its
/// colours and attributes and nothing that moves the cursor or sets a mode, so that [`restore`]
/// puts it above a new shell. Past [`KEPT_MAX`] the oldest lines go.
pub fn kept(p: &mut Parser) -> Vec<u8> {
    kept_within(p, KEPT_MAX)
}

fn kept_within(p: &mut Parser, max: usize) -> Vec<u8> {
    let alt = p.screen().alternate_screen();
    if alt {
        p.process(b"\x1b[?47l");
    }
    let mut out = Vec::new();
    history_lines(p, &mut out);
    let screen = p.screen();
    let last = screen
        .rows(0, u16::MAX)
        .enumerate()
        .filter(|(_, text)| !text.trim().is_empty())
        .last()
        .map_or(0, |(row, _)| row + 1);
    for line in screen.rows_formatted(0, u16::MAX).take(last) {
        out.extend(line);
        out.extend(b"\x1b[m\r\n");
    }
    if alt {
        p.process(b"\x1b[?47h");
    }
    if out.len() > max {
        // Whole lines only: from the first line starting within the last `max` bytes.
        let cut = out.len() - max;
        let start = out[cut..]
            .windows(2)
            .position(|pair| pair == b"\r\n")
            .map_or(out.len(), |at| cut + at + 2);
        out.drain(..start);
    }
    out
}

/// Put output [`kept`] from a shell before a restart at the top of a new shell's screen, and a dim
/// line under it saying when it was kept (`when`), so the new shell's prompt comes below.
pub fn restore(p: &mut Parser, kept: &[u8], when: &str) {
    p.process(kept);
    p.process(format!("\x1b[2mRestored output from {when}\x1b[m\r\n").as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Return history text, oldest first, and its line count.
    fn history_of(p: &mut Parser) -> (String, usize) {
        p.screen_mut().set_scrollback(usize::MAX);
        let seen = (p.screen().contents(), p.screen().scrollback());
        p.screen_mut().set_scrollback(0);
        seen
    }

    /// Replay `live` into a fresh parser, which stands in for the terminal on the other end.
    fn replayed(live: &mut Parser) -> Parser {
        let (rows, cols) = live.screen().size();
        let mut terminal = parser(rows, cols);
        terminal.process(&replay(live, false));
        terminal
    }

    #[test]
    fn a_replay_brings_back_the_history_and_the_screen() {
        let mut live = parser(3, 20);
        live.process(
            b"\x1b[1mone\x1b[m\r\n\x1b[31mtwo\x1b[m\r\n  three\r\nfour\r\n\x1b[42mfi\x1b[mve",
        );
        let mut terminal = replayed(&mut live);
        assert_eq!(
            terminal.screen().contents_formatted(),
            live.screen().contents_formatted()
        );
        assert_eq!(
            terminal.screen().cursor_position(),
            live.screen().cursor_position()
        );
        // Once, not twice: the replay must not leave its own copy of the screen in the history.
        assert_eq!(history_of(&mut terminal), history_of(&mut live));
        assert_eq!(history_of(&mut live).1, 2);
    }

    #[test]
    fn a_full_screen_program_returns_over_the_shell_it_hid() {
        let mut live = parser(3, 20);
        live.process(b"a\r\nb\r\nc\r\n$ vim\r\n\x1b[?1049h\x1b[Hbuffer\x1b[2;1H~");
        let mut terminal = replayed(&mut live);
        assert_eq!(terminal.screen().contents(), live.screen().contents());
        assert!(live.screen().alternate_screen());
        assert_eq!(live.screen().scrollback(), 0);

        for p in [&mut live, &mut terminal] {
            p.process(b"\x1b[?1049l");
        }
        assert_eq!(terminal.screen().contents(), live.screen().contents());
        assert_eq!(
            terminal.screen().cursor_position(),
            live.screen().cursor_position()
        );
        assert_eq!(history_of(&mut terminal), history_of(&mut live));
    }

    #[test]
    fn the_title_comes_back() {
        let mut live = parser(3, 20);
        live.process(b"\x1b]2;make test\x07$ ");
        assert_eq!(replayed(&mut live).callbacks().title, b"make test");
    }

    #[test]
    fn focus_and_colour_scheme_reports_come_back() {
        let mut live = parser(3, 20);
        live.process(b"\x1b[?1004;2031h$ ");
        // The scheme is asked for only on a program's behalf, never at a bare shell's prompt.
        assert!(replay(&mut live, true).ends_with(b"\x1b[?1004h\x1b[?2031h\x1b[?996n"));
        assert!(replay(&mut live, false).ends_with(b"\x1b[?1004h\x1b[?2031h"));
        let kept = replayed(&mut live);
        assert!(kept.callbacks().focus_reports && kept.callbacks().scheme_reports);
        // Off again, as a program leaving does it.
        live.process(b"\x1b[?1004l\x1b[?2031l");
        let kept = replayed(&mut live);
        assert!(!kept.callbacks().focus_reports && !kept.callbacks().scheme_reports);
        assert!(!replay(&mut live, true).ends_with(b"\x1b[?996n"));
    }

    /// Kept output put above a new shell brings back each line with its colours, the shell's
    /// screen behind a full-screen program and not the program's, and nothing but lines.
    #[test]
    fn kept_output_comes_back_above_a_new_shell() {
        let mut live = parser(3, 20);
        live.process(b"\x1b[1mone\x1b[m\r\n\x1b[31mtwo\x1b[m\r\nthree\r\n$ vim\r\n");
        live.process(b"\x1b]2;vim\x07\x1b[?1049h\x1b[Hbuffer\x1b[2;1H~");
        let kept = kept(&mut live);
        // The program is still the one on screen.
        assert!(live.screen().alternate_screen());
        let text = String::from_utf8_lossy(&kept);
        assert!(
            !text.contains("buffer") && text.contains("$ vim"),
            "{text:?}"
        );
        assert!(!text.contains("\x1b[?") && !text.contains("\x1b]") && !text.contains('H'));

        let mut new = parser(3, 50);
        restore(&mut new, &kept, "14 Dec 2026, 18:03");
        new.process(b"$ ");
        assert_eq!(history_of(&mut new), ("one\ntwo\nthree".into(), 3));
        assert_eq!(
            new.screen().contents(),
            "$ vim\nRestored output from 14 Dec 2026, 18:03\n$ "
        );
        let cell = |p: &Parser, row, col| {
            let cell = p.screen().cell(row, col).unwrap();
            (cell.bold(), cell.dim(), cell.fgcolor())
        };
        new.screen_mut().set_scrollback(3);
        assert_eq!(cell(&new, 0, 0), (true, false, vt100::Color::Default));
        assert_eq!(cell(&new, 1, 0), (false, false, vt100::Color::Idx(1)));
        new.screen_mut().set_scrollback(0);
        assert!(cell(&new, 1, 0).1 && !cell(&new, 2, 0).1);
        assert!(new.callbacks().title.is_empty());
    }

    /// Past the cap the oldest lines go, whole, and what is kept still restores.
    #[test]
    fn kept_output_keeps_the_newest_lines_within_its_cap() {
        let mut live = parser(3, 20);
        for n in 0..100 {
            live.process(format!("\x1b[32mline {n}\x1b[m\r\n").as_bytes());
        }
        let all = kept(&mut live);
        let capped = kept_within(&mut live, all.len() / 2);
        assert!(capped.len() <= all.len() / 2 && all.ends_with(&capped));
        assert!(String::from_utf8_lossy(&capped).contains("line 99"));
        let mut new = parser(3, 20);
        restore(&mut new, &capped, "now");
        let (history, _) = history_of(&mut new);
        let first = history.lines().next().unwrap();
        assert!(first.starts_with("line ") && first != "line 0", "{first:?}");
        assert!(kept(&mut parser(3, 20)).is_empty());
    }

    #[test]
    fn shrinking_keeps_the_latest_lines() {
        // On the shell's own screen, and on the one a full-screen program hides.
        for program in ["", "\x1b[?1049hvim"] {
            let mut p = parser(5, 20);
            p.process(format!("1\r\n2\r\n3\r\n4\r\n5{program}").as_bytes());
            resize(&mut p, 3, 20);
            p.process(b"\x1b[?1049l");
            assert_eq!(p.screen().contents(), "3\n4\n5", "{program:?}");
            assert_eq!(history_of(&mut p), ("1\n2\n3".into(), 2), "{program:?}");
        }
    }
}

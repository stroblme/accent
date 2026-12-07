//! A formula's TeX with the commands that give their argument a class rewritten where
//! pulldown-latex 0.8 misreads them (ISSUES.md), into forms it reads as MathJax sets them.
//!
//! pulldown-latex takes the argument of `\mathop` and `\operatorname` for the operator's name,
//! so `\mathop{\times}` showed `\times`, and it gives `\mathbin`, `\mathrel` and the like their
//! class only for a single character, not for a command such as `\times`. Even then its MathML
//! spaces an operator by the operator dictionary, not by its class, so a class command that
//! changes a symbol's class sets it as an ordinary atom with the space of the class around it.
//! It knows neither `\operatorname*` nor `\DeclareMathOperator`, and takes `\limits` only
//! after some functions.
//!
//! Its `\newcommand` wants the name in braces and a count of arguments, even `[0]`, takes no
//! name it has defined already, and `\renewcommand` none it has not, a command it has built in
//! too. So each definition is taken out to the front of the formula, where it sets nothing,
//! written in that form, `\newcommand` the first time its name is defined and `\renewcommand`
//! after; a macro without arguments also stands for its body where it is used, as a declared
//! operator does, so a class command in it is spaced where it lands. braket's simple forms,
//! which MathJax loads by itself, and bm's `\bm` are defined for a formula that uses them.

use super::html::math_error;
use pulldown_latex::event::{Content, DelimiterType, Event, ScriptType, Visual};
use pulldown_latex::{Parser, Storage};
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ops::Range;

/// The class commands pulldown-latex reads right when their argument is one character.
const CLASSES: [&str; 7] = [
    "mathbin",
    "mathrel",
    "mathord",
    "mathopen",
    "mathclose",
    "mathpunct",
    "mathinner",
];

/// The commands that define an operator or a macro, which holds for the whole page whichever
/// formula defines it.
const DEFINE: [&str; 6] = [
    "DeclareMathOperator",
    "newcommand",
    "renewcommand",
    "providecommand",
    "def",
    "let",
];

/// braket's simple forms, as braket.sty defines them but in a group for its `\mathinner`, which
/// pulldown-latex misreads, and with `\set`'s bar a plain one; and bm's `\bm`. An argument
/// keeps its braces in pulldown-latex (ISSUES.md), so `#1` is braced where it is used.
const SHIM: &str = concat!(
    r"\newcommand{\bra}[1]{{\langle#1|}}",
    r"\newcommand{\ket}[1]{{|#1\rangle}}",
    r"\newcommand{\braket}[1]{{\langle#1\rangle}}",
    r"\newcommand{\set}[1]{{\{\,#1\,\}}}",
    r"\newcommand{\bm}[1]{\boldsymbol{#1}}",
);

/// The definitions in `formulas` that hold, read alone, which each formula of their page is
/// read after: MathJax keeps an operator or a macro one formula defines for the whole page. The
/// operators go first, so a macro's body finds one declared after it.
pub fn declarations<'a>(formulas: impl IntoIterator<Item = &'a str>) -> String {
    let (mut operators, mut macros) = (String::new(), String::new());
    for tex in formulas {
        for (r, whole) in definitions(tex) {
            let def = &tex[r];
            if whole && math_error(def).is_none() {
                let out = match def.starts_with("\\DeclareMathOperator") {
                    true => &mut operators,
                    false => &mut macros,
                };
                out.push_str(def);
                // `\let\eps\varepsilon` ends in a name the next letter would run on.
                if def.ends_with(|c: char| c.is_ascii_alphabetic()) {
                    out.push(' ');
                }
            }
        }
    }
    operators + &macros
}

/// Where each definition in `tex` is written, and whether it is whole: one whose end accent
/// cannot tell runs to the end of `tex`, for pulldown-latex to say what is wrong with it.
pub(crate) fn definitions(tex: &str) -> Vec<(Range<usize>, bool)> {
    let mut out = Vec::new();
    let mut rest = tex;
    while let Some(i) = rest.find('\\') {
        let at = &rest[i..];
        let start = tex.len() - at.len();
        let (cs, after) = control_sequence(at);
        rest = match DEFINE
            .contains(&&cs[1..])
            .then(|| definition(&cs[1..], after))
        {
            Some(Some((_, end))) => {
                out.push((start..tex.len() - end.len(), true));
                end
            }
            Some(None) => {
                out.push((start..tex.len(), false));
                after
            }
            None => after,
        };
    }
    out
}

/// Whether `text` may hold a definition: a quick test before its formulas are read for
/// [`declarations`].
pub(crate) fn may_define(text: &str) -> bool {
    let commands = [
        "\\DeclareMathOperator",
        "newcommand",
        "\\providecommand",
        "\\def",
        "\\let",
    ];
    commands.iter().any(|c| text.contains(c))
}

/// `tex` with every class command pulldown-latex would misread rewritten, and every definition
/// in the form it reads, before the rest.
pub(super) fn atoms(tex: &str) -> Cow<'_, str> {
    let commands = ["\\math", "\\operatorname", "limits"];
    let shim = ["\\bra", "\\ket", "\\set", "\\bm"];
    let shimmed = shim.iter().any(|c| tex.contains(c));
    if !shimmed && !may_define(tex) && !commands.iter().any(|c| tex.contains(c)) {
        return Cow::Borrowed(tex);
    }
    let pass = Pass::default();
    let rest = match shimmed {
        true => pass.rewrite(&format!("{SHIM}{tex}")),
        false => pass.rewrite(tex),
    };
    let mut out = pass.definitions.into_inner();
    // pulldown-latex gives a script right after `\newcommand` to nothing it shows; after an
    // empty group it sets it as it sets one opening a formula.
    if !out.is_empty() && rest.trim_start().starts_with(['^', '_']) {
        out.push_str("{}");
    }
    Cow::Owned(out + &rest)
}

/// A definition as accent reads it.
enum Definition<'a> {
    /// `\DeclareMathOperator`, starred or not: the name and the operator's name as it is set.
    Operator {
        name: &'a str,
        star: bool,
        text: &'a str,
    },
    /// `\newcommand` and its kin, `\providecommand` defining a name only once: the name, its
    /// count of arguments and the first one's default, and the body.
    Command {
        provide: bool,
        name: &'a str,
        count: &'a str,
        default: Option<&'a str>,
        body: &'a str,
    },
    /// `\def`: the name, its parameter text and the body.
    Def {
        name: &'a str,
        params: &'a str,
        body: &'a str,
    },
    /// `\let`: the name and the token it stands for.
    Let { name: &'a str, token: &'a str },
}

/// The definition `\command` makes of what follows it, `after`, and what follows the definition;
/// `None` where it is not one accent can read.
fn definition<'a>(command: &str, after: &'a str) -> Option<(Definition<'a>, &'a str)> {
    match command {
        "DeclareMathOperator" => {
            let (star, after) = star(after);
            let (cs, after) = argument(after)?;
            let (text, rest) = argument(after)?;
            let name = cs.trim().strip_prefix('\\')?;
            if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphabetic()) {
                return None;
            }
            Some((Definition::Operator { name, star, text }, rest))
        }
        "newcommand" | "renewcommand" | "providecommand" => {
            let (cs, after) = token_or_group(star(after).1)?;
            let (name, _) = name(cs.trim()).filter(|(_, tail)| tail.is_empty())?;
            let (count, default, after) = match optional(after) {
                Some((count, after)) => match optional(after) {
                    Some((default, after)) => (count, Some(default), after),
                    None => (count, None, after),
                },
                None => ("0", None, after),
            };
            let (body, rest) = token_or_group(after)?;
            let provide = command == "providecommand";
            let def = Definition::Command {
                provide,
                name,
                count,
                default,
                body,
            };
            Some((def, rest))
        }
        "def" => {
            let (name, after) = name(after.trim_start())?;
            let (params, _) = after.split_once('{')?;
            if params.contains(['}', '%']) {
                return None;
            }
            let (body, rest) = token_or_group(&after[params.len()..])?;
            let params = params.trim_start();
            Some((Definition::Def { name, params, body }, rest))
        }
        "let" => {
            let (name, after) = name(after.trim_start())?;
            let after = after.trim_start();
            let after = after.strip_prefix('=').unwrap_or(after).trim_start();
            if after.starts_with(['{', '}']) {
                return None;
            }
            let (token, rest) = token_or_group(after)?;
            Some((Definition::Let { name, token }, rest))
        }
        _ => None,
    }
}

/// The name of the control sequence `s` starts with, backslash and all, and what follows it.
fn name(s: &str) -> Option<(&str, &str)> {
    s.starts_with('\\')
        .then(|| control_sequence(s))
        .filter(|(cs, _)| cs.len() > 1)
}

/// An optional argument in brackets after any spaces, and what follows it.
fn optional(s: &str) -> Option<(&str, &str)> {
    let s = s.trim_start().strip_prefix('[')?;
    let end = s.find(']')?;
    Some((&s[..end], &s[end + 1..]))
}

/// One formula's pass: the operators `\DeclareMathOperator` has named so far, and the macros
/// without arguments, by the name a use stands for, as `\operatorname` and its argument or as
/// the macro's body; how many uses it has put in, which stops a name declared as itself; and the
/// definitions for pulldown-latex, in the form it reads, with the names they define.
#[derive(Default)]
struct Pass {
    declared: RefCell<HashMap<String, String>>,
    expanded: Cell<u32>,
    definitions: RefCell<String>,
    defined: RefCell<HashSet<String>>,
}

impl Pass {
    /// `tex`, or an argument in it, with each command rewritten.
    fn rewrite(&self, tex: &str) -> String {
        let mut out = String::with_capacity(tex.len());
        self.rewrite_onto(&mut out, tex);
        out
    }

    /// [`Self::rewrite`] onto the end of `out`, what stands before `tex` in its group.
    fn rewrite_onto(&self, out: &mut String, tex: &str) {
        let mut rest = tex;
        while let Some(i) = rest.find('\\') {
            out.push_str(&rest[..i]);
            // Nothing before it in its group, or an opening delimiter: no atom to space it from.
            let first = matches!(
                out.trim_end().chars().last(),
                None | Some('{' | '&' | '(' | '[' | '\\')
            );
            let (cs, after) = control_sequence(&rest[i..]);
            // A declared operator's or a macro's name stands for it, read with what follows it
            // after what precedes it, a letter kept from running on from a command's name. As
            // the argument of what precedes it, it is that whole argument, as TeX takes one.
            let declared = self.declared.borrow().get(&cs[1..]).cloned();
            if let Some(op) = declared.filter(|_| self.expanded.get() < 100) {
                self.expanded.set(self.expanded.get() + 1);
                let letter = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphabetic());
                let op = match argument_after(out) {
                    true => format!("{{{op}}}"),
                    false if letter(out.chars().last()) && letter(op.chars().next()) => {
                        format!(" {op}")
                    }
                    false => op,
                };
                return self.rewrite_onto(out, &format!("{op}{after}"));
            }
            rest = match self.command(&cs[1..], after, first) {
                Some((rewritten, after)) => {
                    out.push_str(&rewritten);
                    after
                }
                None => {
                    out.push_str(cs);
                    after
                }
            };
        }
        out.push_str(rest);
    }

    /// The command `\name` and what follows it rewritten, or `None` where pulldown-latex reads it
    /// right as it is; `first` where nothing stands before it to space it from.
    fn command<'a>(&self, name: &str, after: &'a str, first: bool) -> Option<(String, &'a str)> {
        match name {
            "mathop" => {
                let (arg, rest) = argument(after)?;
                Some(self.op(arg, "mathord", "", rest))
            }
            "operatorname" => {
                let (star, after) = star(after);
                let (arg, rest) = argument(after)?;
                Some(self.operatorname(arg, star, rest))
            }
            // Named for what follows, which sets nothing where it stands.
            _ if DEFINE.contains(&name) => {
                let (def, rest) = definition(name, after)?;
                self.define(def);
                Some((String::new(), rest))
            }
            _ if CLASSES.contains(&name) => {
                let (arg, rest) = argument(after)?;
                Some(self.class(name, arg, rest, first))
            }
            // `\sin\limits`: pulldown-latex takes `\limits` after `\mathop` alone of the functions.
            _ => {
                let next = after.trim_start();
                let modifier = next.starts_with('\\').then(|| control_sequence(next).0);
                if !matches!(modifier, Some("\\limits" | "\\nolimits")) {
                    return None;
                }
                let function = content(&format!("\\{name}"), |c| match c {
                    Content::Function(f) => Some(f.to_string()),
                    _ => None,
                })?;
                Some((format!("\\mathop{{{function}}}"), after))
            }
        }
    }

    /// Takes `def` in: an operator for its uses to stand for, and a macro for pulldown-latex, its
    /// body rewritten, defined anew the first time and redefined after. One without arguments, a
    /// `\let` too, also stands for its body as written, rewritten where it is used, since
    /// pulldown-latex expands no macro that stands alone as an argument (ISSUES.md).
    fn define(&self, def: Definition) {
        let (name, body) = match def {
            Definition::Operator { name, star, text } => {
                let star = if star { "*" } else { "" };
                let op = format!("\\operatorname{star}{{{text}}}");
                self.declared.borrow_mut().insert(name.to_string(), op);
                return;
            }
            Definition::Command {
                provide,
                name,
                count,
                default,
                body,
            } => {
                let again = self.defined.borrow().contains(name);
                if provide && again {
                    return;
                }
                let new = if again { "renew" } else { "new" };
                let rewritten = self.rewrite(body);
                let default = default.map(|d| format!("[{d}]")).unwrap_or_default();
                let def = format!("\\{new}command{{{name}}}[{count}]{default}{{{rewritten}}}");
                self.definitions.borrow_mut().push_str(&def);
                let plain = count.trim() == "0" && default.is_empty();
                (name, plain.then_some(body))
            }
            Definition::Def { name, params, body } => {
                let def = format!("\\def{name}{params}{{{}}}", self.rewrite(body));
                self.definitions.borrow_mut().push_str(&def);
                (name, params.is_empty().then_some(body))
            }
            Definition::Let { name, token } => {
                let def = format!("\\let{name}={token} ");
                self.definitions.borrow_mut().push_str(&def);
                (name, Some(token))
            }
        };
        self.defined.borrow_mut().insert(name.to_string());
        let mut declared = self.declared.borrow_mut();
        match body {
            Some(body) => declared.insert(name[1..].to_string(), body.to_string()),
            None => declared.remove(&name[1..]),
        };
    }

    /// `\operatorname`'s argument set upright, as MathJax sets it, with its limits beside it, or
    /// above and below in display where starred, and what follows it. A plain name without the star
    /// pulldown-latex reads right itself.
    fn operatorname<'a>(&self, arg: &str, star: bool, rest: &'a str) -> (String, &'a str) {
        let arg = arg.trim();
        if !star && plain(arg) {
            return (format!("\\operatorname{{{arg}}}"), rest);
        }
        self.op(arg, "mathrm", if star { "" } else { "\\nolimits" }, rest)
    }

    /// An operator of `arg` that pulldown-latex reads right, followed by `limits`, and what follows
    /// it. A symbol is its character, made the operator itself; a name, plain or upright, is set as
    /// `\sin` is; anything else, a single letter too, which pulldown-latex would make an operator
    /// symbol, is a group in `font`, whose limits `\mathop` places as it does a symbol's.
    fn op<'a>(&self, arg: &str, font: &str, limits: &str, rest: &'a str) -> (String, &'a str) {
        let arg = arg.trim();
        if let Some((c, _)) = symbol(arg) {
            return (format!("\\mathop{{{c}}}{limits}"), rest);
        }
        if let Some(name) = upright(arg)
            .or(plain(arg).then_some(arg))
            .filter(|name| name.chars().nth(1).is_some())
        {
            return (format!("\\mathop{{{name}}}{limits}"), rest);
        }
        // pulldown-latex spaces a function's name from what follows, but not a group: the thin space
        // TeX sets between an operator and an ordinary atom goes after the group's limits.
        let (modifiers, rest) = modifiers(rest);
        let (scripts, rest) = self.scripts(rest);
        let thin = if ordinary_next(rest) { "\\," } else { "" };
        let group = self.rewrite(arg);
        let op = format!("\\mathop\\{font}{{{group}}}{limits}{modifiers}{scripts}{thin}");
        (op, rest)
    }

    /// `\name{arg}`, a class command but `\mathop`, and what follows it. A symbol of that class
    /// already, or any symbol where the class takes no space, is that class's to pulldown-latex, and
    /// one operator, as `\overset{!}{=}` is, is spaced as its core is. Anything else is an ordinary
    /// atom with the space of the class on each side that has a neighbour, after its scripts: a run
    /// of symbols set close, as TeX sets `:=`, or the group it is.
    fn class<'a>(&self, name: &str, arg: &str, rest: &'a str, first: bool) -> (String, &'a str) {
        let (before, after) = spaces(name);
        let pieces = pieces(arg).unwrap_or_default();
        match pieces[..] {
            [
                Piece {
                    symbol: Some((c, class)),
                    ..
                },
            ] if class == name || before.is_empty() && after.is_empty() => {
                return (format!("\\{name}{{{c}}}"), rest);
            }
            [
                Piece {
                    symbol: None,
                    operator: true,
                },
            ] => return (format!("\\{name}{{{}}}", self.rewrite(arg)), rest),
            _ if before.is_empty() && after.is_empty() => {
                return (format!("\\{name}{{{}}}", self.rewrite(arg)), rest);
            }
            _ => {}
        }
        let symbols: Option<String> = (pieces.iter())
            .map(|p| p.symbol.map(|(c, _)| format!("\\mathord{{{c}}}")))
            .collect();
        let atom = symbols
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.rewrite(arg));
        let (scripts, rest) = self.scripts(rest);
        let before = if first { "" } else { before };
        let after = if ends(rest) { "" } else { after };
        (format!("{before}\\mathord{{{atom}}}{scripts}{after}"), rest)
    }

    /// The scripts after an atom, their arguments rewritten, and what follows them.
    fn scripts<'a>(&self, mut rest: &'a str) -> (String, &'a str) {
        let mut out = String::new();
        loop {
            let next = rest.trim_start();
            let Some(mark) = next.chars().next().filter(|c| matches!(c, '_' | '^')) else {
                break;
            };
            // A macro's parameter may stand here, which its use fills in.
            let Some((arg, after)) = token_or_group(&next[1..]) else {
                break;
            };
            out.push_str(&format!("{mark}{{{}}}", self.rewrite(arg)));
            rest = after;
        }
        (out, rest)
    }
}

/// Whether what follows `out` is the argument of what precedes it: a script's, or a command's
/// that cannot stand alone, as `\hat` and `\frac` cannot, or a macro's with arguments.
fn argument_after(out: &str) -> bool {
    let before = out.trim_end();
    let word = before.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    if word.len() == before.len() {
        return before.ends_with(['^', '_']);
    }
    let storage = Storage::new();
    let cs = &before[word.len().saturating_sub(1)..];
    word.ends_with('\\') && Parser::new(cs, &storage).any(|e| e.is_err())
}

/// The `\limits` and `\nolimits` after an operator, and what follows them.
fn modifiers(mut rest: &str) -> (String, &str) {
    let mut out = String::new();
    loop {
        let next = rest.trim_start();
        let (cs, after) = match next.starts_with('\\') {
            true => control_sequence(next),
            false => break,
        };
        if !matches!(cs, "\\limits" | "\\nolimits") {
            break;
        }
        out.push_str(cs);
        rest = after;
    }
    (out, rest)
}

/// Whether an ordinary atom follows, which TeX sets a thin space before after an operator: not
/// a relation, a binary operator, a delimiter or punctuation, which space or fence themselves,
/// nor a function's name, which pulldown-latex spaces, nor a space or the end of the group.
fn ordinary_next(rest: &str) -> bool {
    let next = rest.trim_start();
    if ends(next) {
        return false;
    }
    if next.starts_with('{') {
        return true;
    }
    let Some((token, _)) = token_or_group(next) else {
        return false;
    };
    let storage = Storage::new();
    match Parser::new(token, &storage).collect::<Result<Vec<_>, _>>() {
        // A command that takes arguments: a fraction, a root, a font, `\left`.
        Err(_) => true,
        Ok(events) => matches!(
            events.first(),
            Some(Event::Content(
                Content::Ordinary { .. } | Content::Number(_) | Content::LargeOp { .. }
            ))
        ),
    }
}

/// The space TeX sets on either side of an atom of the class `\name` gives, between ordinary
/// atoms, as the commands pulldown-latex reads: a medium space round a binary operator, a thick
/// one round a relation, a thin one after punctuation and round an inner atom.
fn spaces(name: &str) -> (&'static str, &'static str) {
    match name {
        "mathbin" => ("\\:", "\\:"),
        "mathrel" => ("\\;", "\\;"),
        "mathpunct" => ("", "\\,"),
        "mathinner" => ("\\,", "\\,"),
        _ => ("", ""),
    }
}

/// Whether `rest` holds nothing more of its group to space an atom from: the end of the group,
/// of a cell or line, or a closing delimiter.
fn ends(rest: &str) -> bool {
    let next = rest.trim_start();
    next.is_empty()
        || next.starts_with(['}', '&', ')', ']'])
        || ["\\\\", "\\right", "\\end"]
            .iter()
            .any(|e| next.starts_with(e))
}

/// One atom of what pulldown-latex reads: its character and the class command of its class
/// where it is a single symbol, and whether it is an operator, decorated or not, which MathML
/// spaces as that operator.
#[derive(Clone, Copy)]
struct Piece {
    symbol: Option<(char, &'static str)>,
    operator: bool,
}

/// The atoms of `tex` at its top level; `None` where it does not parse.
fn pieces(tex: &str) -> Option<Vec<Piece>> {
    let storage = Storage::new();
    let events: Vec<Event> = Parser::new(tex, &storage)
        .filter(|e| !matches!(e, Ok(Event::StateChange(_))))
        .collect::<Result<_, _>>()
        .ok()?;
    let mut rest = &events[..];
    let mut out = Vec::new();
    while !rest.is_empty() {
        let (p, after) = piece(rest)?;
        out.push(p);
        rest = after;
    }
    Some(out)
}

/// The first atom of `events`, and the events after it.
fn piece<'e, 'a>(events: &'e [Event<'a>]) -> Option<(Piece, &'e [Event<'a>])> {
    let plain = |operator| Piece {
        symbol: None,
        operator,
    };
    let (first, mut rest) = events.split_first()?;
    let piece = match first {
        Event::Content(c) => Piece {
            symbol: symbol_of(c),
            operator: !matches!(
                c,
                Content::Ordinary { .. }
                    | Content::Number(_)
                    | Content::Text(_)
                    | Content::Function(_)
            ),
        },
        // A base and its one or two scripts, decorating it.
        Event::Script { ty, .. } => {
            let (base, after) = piece(rest)?;
            rest = after;
            for _ in 0..if *ty == ScriptType::SubSuperscript {
                2
            } else {
                1
            } {
                rest = piece(rest)?.1;
            }
            plain(base.operator)
        }
        Event::Visual(visual) => {
            let (inner, after) = piece(rest)?;
            rest = after;
            if matches!(visual, Visual::Root | Visual::Fraction(_)) {
                rest = piece(rest)?.1;
            }
            plain(*visual == Visual::Negation && inner.operator)
        }
        Event::Begin(_) => {
            let mut inside = Vec::new();
            while !matches!(rest.first(), None | Some(Event::End)) {
                let (p, after) = piece(rest)?;
                inside.push(p);
                rest = after;
            }
            rest = rest.get(1..)?;
            plain(matches!(inside[..], [Piece { operator: true, .. }]))
        }
        _ => plain(false),
    };
    Some((piece, rest))
}

/// The one symbol `arg` is, such as `×` for `\times`, and the class command of its class.
fn symbol(arg: &str) -> Option<(char, &'static str)> {
    content(arg, symbol_of)
}

/// The symbol `c` is, and the class command of its class, though not a letter, which keeps its
/// look as the group pulldown-latex makes of it, nor a sized or small one such as `\big|`,
/// whose character is set at its natural size; a brace or another character special to TeX
/// cannot stand in for its command.
fn symbol_of(c: &Content) -> Option<(char, &'static str)> {
    let symbol = match *c {
        Content::BinaryOp {
            content,
            small: false,
        } => (content, "mathbin"),
        Content::LargeOp {
            content,
            small: false,
        } => (content, "mathop"),
        Content::Delimiter {
            content,
            size: None,
            ty,
        } => match ty {
            DelimiterType::Open => (content, "mathopen"),
            DelimiterType::Close => (content, "mathclose"),
            DelimiterType::Fence => (content, "mathord"),
        },
        Content::Punctuation(content) => (content, "mathpunct"),
        Content::Ordinary {
            content,
            stretchy: false,
        } if !content.is_alphanumeric() => (content, "mathord"),
        Content::Relation {
            content,
            small: false,
        } => {
            let mut buf = [0; 8];
            let text = std::str::from_utf8(content.encode_utf8_to_buf(&mut buf)).ok()?;
            let mut chars = text.chars();
            let c = chars.next()?;
            (chars.next().is_none().then_some(c)?, "mathrel")
        }
        _ => return None,
    };
    (!"{}%&#_^~\\$".contains(symbol.0)).then_some(symbol)
}

/// The name `\rm name` or `\mathrm{name}` sets upright.
fn upright(arg: &str) -> Option<&str> {
    let name = match arg.strip_prefix("\\rm") {
        Some(name) if name.starts_with(char::is_whitespace) => name.trim(),
        _ => arg.strip_prefix("\\mathrm{")?.strip_suffix('}')?,
    };
    plain(name).then_some(name)
}

/// Whether `s` is a name pulldown-latex can set as written.
fn plain(s: &str) -> bool {
    s.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == ' ' || c == '-')
}

/// What `read` makes of `tex`, where pulldown-latex reads it as one piece of content.
fn content<T>(tex: &str, read: impl FnOnce(&Content) -> Option<T>) -> Option<T> {
    let storage = Storage::new();
    let events = Parser::new(tex, &storage)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    match &events[..] {
        [Event::Content(c)] => read(c),
        _ => None,
    }
}

/// The control sequence `s` starts with, backslash included, and what follows it: the run of
/// letters after the backslash, or the one character that is not a letter.
fn control_sequence(s: &str) -> (&str, &str) {
    let name = &s[1..];
    let len = match name.find(|c: char| !c.is_ascii_alphabetic()) {
        Some(0) => name.chars().next().map_or(0, char::len_utf8),
        Some(n) => n,
        None => name.len(),
    };
    s.split_at(1 + len)
}

/// A command's argument, as TeX reads one after any spaces: a braced group's content, or a
/// single token; and what follows it. `None` at the end of a group or for an unclosed one, and
/// for a macro's parameter, which only the macro's use fills in.
fn argument(s: &str) -> Option<(&str, &str)> {
    let (arg, rest) = token_or_group(s)?;
    (!arg.contains('#')).then_some((arg, rest))
}

fn token_or_group(s: &str) -> Option<(&str, &str)> {
    let s = s.trim_start();
    let Some(group) = s.strip_prefix('{') else {
        if s.starts_with('\\') {
            return Some(control_sequence(s));
        }
        let c = s.chars().next().filter(|&c| c != '}')?;
        return Some(s.split_at(c.len_utf8()));
    };
    let mut depth = 0;
    let mut chars = group.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '{' => depth += 1,
            '}' if depth == 0 => return Some((&group[..i], &group[i + 1..])),
            '}' => depth -= 1,
            _ => {}
        }
    }
    None
}

/// Whether a starred form follows, as `\operatorname*`, and what follows the star.
fn star(s: &str) -> (bool, &str) {
    match s.trim_start().strip_prefix('*') {
        Some(rest) => (true, rest),
        None => (false, s),
    }
}

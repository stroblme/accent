#!/bin/sh
# The drills `make drills` runs, each in a headless launch of its own (build-aux/headless.sh) and
# held against what it has to print. `install_bench_hooks` (apps/gtk/src/bench/mod.rs) says what
# each `ACCENT_BENCH_*` value exercises.
#
# Usage: build-aux/drills.sh <accent binary> <libpdfium> [drill…]
# Without drill names it runs every `drill_*` function below, in order.
set -eu
accent=$1 pdfium=$2
shift 2
repo=$(cd "$(dirname "$0")/.." && pwd)
fake_lsp=$repo/build-aux/fake-lsp.py

# launch <seconds> [VAR=value…]: one run on the scratch vault.
launch() {
	secs=$1
	shift
	env "$@" timeout "$secs" "$accent" "$vault"
}

# expect <name> [<kind>]: the `bench <kind>` lines in the output file <name> are the ones in
# apps/gtk/src/bench/<name>.expected. Written to a file first, so a run that crashes or times out
# fails on its exit status as well.
expect() {
	grep "^bench ${2:+$2 }" "$dir/$1" | diff -u "$repo/apps/gtk/src/bench/$1.expected" -
}

# has <file> <line>…: each line is in the file as printed, or the file is shown.
has() {
	file=$1
	shift
	for line; do grep -qxF -- "$line" "$file" || { cat "$file"; return 1; }; done
}

# servers: the scratch vault's language servers, one `<language> = [<command>]` per line on stdin.
servers() {
	mkdir -p "$XDG_CONFIG_HOME/accent"
	{ echo "[vaults.\"$vault\".lsp.servers]"; cat; } >"$XDG_CONFIG_HOME/accent/config.toml"
}

drill_bibliography() {
	launch 90 ACCENT_BENCH_BIBLIOGRAPHY=1
}

drill_keys() {
	launch 60 ACCENT_BENCH_KEYS=1 >"$dir/keys"
	expect keys
}

# A note's picture written from outside after the note opened takes the place of its missing sign.
drill_picture_arrives() {
	printf '![a](a.png)\n' >"$vault/note.md"
	cp "$repo/docs/guide/social-preview.png" "$vault/b.png"
	launch 60 ACCENT_BENCH_PREVIEW_LOOK=change:note.md,a.png,b.png >"$dir/arrives"
	if ! grep -q '^bench preview_look before .*/a.png loaded=false ' "$dir/arrives" ||
		! grep -q '^bench preview_look changed .*/a.png loaded=true ' "$dir/arrives"; then
		cat "$dir/arrives"
		return 1
	fi
}

drill_close() {
	echo "# Note" >"$vault/note.md"
	launch 60 ACCENT_BENCH_CLOSE=1
}

drill_goto() {
	echo "# Alpha" >"$vault/alpha.md"
	echo "# Beta" >"$vault/beta.md"
	launch 60 ACCENT_BENCH_SWITCHER=goto:alpha.md,beta.md
}

# Delete on Open Recent's highlighted row forgets that vault while the entry has nothing to delete,
# and leaves the list alone while it takes the character after the caret or the selection. Home
# and End move the highlight while the entry is empty and the caret while it holds text (DESIGN.md,
# Palette).
drill_forget() {
	launch 60 ACCENT_BENCH_SWITCHER=forget >"$dir/forget"
	has "$dir/forget" \
		'bench forget open text="" caret=0 row=0 recent=4' \
		'bench forget empty text="" caret=0 row=0 recent=3' \
		'bench forget typed text="b" caret=1 row=0 recent=3' \
		'bench forget selected text="" caret=0 row=0 recent=3' \
		'bench forget end text="" caret=0 row=3 recent=3' \
		'bench forget home text="" caret=0 row=0 recent=3' \
		'bench forget end_text text="a" caret=1 row=0 recent=3' \
		'bench forget home_text text="a" caret=0 row=0 recent=3'
}

drill_toggle() {
	echo "# Alpha" >"$vault/alpha.md"
	echo "# Beta" >"$vault/beta.md"
	launch 90 ACCENT_BENCH_TABS=toggle:alpha.md,beta.md
}

drill_opens() {
	launch 60 ACCENT_BENCH_TABS=opens >"$dir/opens"
	expect opens opens
}

# Every kind's tab up before its file arrives from a slow host, each read and fetch held 800 ms.
drill_loading() {
	test -e "$pdfium" || { echo "SKIPPED the loading drill: no libpdfium"; return 0; }
	launch 90 ACCENT_BENCH_TABS=loading >"$dir/loading"
	expect loading loading
}

drill_run_command() {
	test -e "$pdfium" || { echo "SKIPPED the Run Command drill: no libpdfium"; return 0; }
	launch 60 ACCENT_BENCH_TABS=commands
}

drill_complete() {
	echo "# Note" >"$vault/note.md"
	servers <<EOF
c = ["python3", "$fake_lsp"]
EOF
	launch 60 ACCENT_BENCH_COMPLETE=note:note.md >"$dir/complete"
	launch 60 ACCENT_BENCH_COMPLETE=code:complete.c >>"$dir/complete"
	expect complete
}

# The C server publishes 50 ms late, so the fixes the hover asks for right after a line typed in
# above the error come before the server has said where the error went.
drill_quickfix() {
	servers <<EOF
c = ["python3", "$fake_lsp", "--actions", "--publish-delay", "0.05"]
python3 = ["python3", "$fake_lsp", "--notebook", "--actions"]
EOF
	launch 60 ACCENT_BENCH_QUICKFIX=fix.c,fix.ipynb >"$dir/quickfix"
	expect quickfix
}

# The debugger's program runs in a terminal tab, so under a scratch HOME.
drill_debug() {
	export HOME="$dir/home"
	mkdir "$HOME"
	python3 -c "import debugpy" 2>/dev/null || { echo "SKIPPED the debugger drill: no debugpy"; return 0; }
	cat >"$vault/demo.py" <<'EOF'
def double(x):
    y = x * 2
    return y

total = double(21)
print("total", total)
EOF
	launch 60 ACCENT_BENCH_DEBUG=demo.py:2 >"$dir/debug"
	expect debug debug
}

# Under a scratch HOME too, since IPython keeps its history in `~/.ipython`. Its budget is a run on
# a loaded host (79 s on AMCOMP, where the main thread laid the long print out for 38 s of it) and
# then a step's own 90 s wait, so a step that never comes says so before the launch is ended, and
# a launch ended anyway shows what it printed until then.
drill_kernel() {
	export HOME="$dir/home"
	mkdir "$HOME"
	python3 -c "import ipykernel" 2>/dev/null || { echo "SKIPPED the kernel drill: no ipykernel"; return 0; }
	launch 180 ACCENT_BENCH_KERNEL=run.ipynb >"$dir/kernel" || { cat "$dir/kernel"; return 1; }
	expect kernel kernel
}

# A kernel left sending no output by an interrupt, which the cells say, and Restart Kernel there.
# Its cell keeps ipykernel's output lock as such an interrupt can, so the drill needs no luck.
drill_kernel_stuck() {
	export HOME="$dir/home"
	mkdir "$HOME"
	python3 -c "import ipykernel" 2>/dev/null || { echo "SKIPPED the stuck kernel drill: no ipykernel"; return 0; }
	launch 150 ACCENT_BENCH_KERNEL=stuck:stuck.ipynb >"$dir/kernel-stuck" || { cat "$dir/kernel-stuck"; return 1; }
	expect kernel-stuck "kernel stuck"
}

# A notebook's cells debugged in its kernel, under a scratch HOME as the kernel's drill is. Its
# budget is a run on a loaded host (38 s on AMCOMP beside 20 spinning loops in a 10-CPU scope) and
# then a step's own 90 s wait, as the kernel drill's is.
drill_notebook_debug() {
	export HOME="$dir/home"
	mkdir "$HOME"
	python3 -c "import ipykernel, debugpy" 2>/dev/null ||
		{ echo "SKIPPED the notebook debugger drill: no ipykernel or debugpy"; return 0; }
	launch 150 ACCENT_BENCH_NOTEBOOK_DEBUG=nbdebug.ipynb >"$dir/notebook-debug" || { cat "$dir/notebook-debug"; return 1; }
	expect notebook-debug nbdebug
}

drill_kernelspec() {
	export HOME="$dir/home" JUPYTER_PATH="$dir/jupyter"
	mkdir "$HOME"
	python3 -c "import ipykernel" 2>/dev/null || { echo "SKIPPED the kernelspec drill: no ipykernel"; return 0; }
	launch 120 ACCENT_BENCH_KERNEL=spec:spec.ipynb >"$dir/kernelspec" || { cat "$dir/kernelspec"; return 1; }
	expect kernelspec kernel
}

drill_notebook_lsp() {
	servers <<EOF
python3 = ["python3", "$fake_lsp", "--notebook", "--saves", "$dir/saves"]
EOF
	launch 90 ACCENT_BENCH_NOTEBOOK_LSP=lsp.ipynb,lsp_marimo.py,"$dir/saves" >"$dir/notebook-lsp"
	expect notebook-lsp
}

# After the Search row, a real Ctrl+Shift+F has to take a selection on the page and one in the find
# bar's box to Search, and leave Search's query alone from that box with nothing selected.
drill_pdf_search() {
	test -e "$pdfium" || { echo "SKIPPED the PDF search drill: no libpdfium"; return 0; }
	launch 60 ACCENT_BENCH_SEARCH=pdf:zebrafish >"$dir/pdf-search"
	has "$dir/pdf-search" \
		'bench search label=pdf rows=["accent-bench-search.pdf | p. 3"]' \
		'bench search pdf opened page=3 matches=1 of 1' \
		'bench search pdf seeded "The third"' \
		'bench search find seeded "names"' \
		'bench search find kept "old query"'
}

# A drawing ring in the pane that is not the active one takes a real press, beside a PDF and beside
# a diagram, and picks the tool on its own tab alone against what that ring shows, and every pane's
# ring is out again after Reload Window (DESIGN.md, PDF).
drill_ring_panes() {
	test -e "$pdfium" || { echo "SKIPPED the ring panes drill: no libpdfium"; return 0; }
	launch 90 ACCENT_BENCH_PDF=ring-panes >"$dir/ring-panes"
	has "$dir/ring-panes" \
		'bench ring panes pdfs greyed=0 of=18' \
		"bench ring panes pdfs window's Line pressed=true a=Line b=Line active=true keyboard=true" \
		'bench ring panes pdfs shown Line pressed=true a=Line b=Read active=true keyboard=true' \
		'bench ring panes pdfs other Circle pressed=true a=Line b=Circle active=true keyboard=true' \
		'bench ring panes diagram held greyed=0 of=16' \
		'bench ring panes diagram Delete Selection pressed=true a=Line deleted=true active=true keyboard=true' \
		'bench ring panes diagram greyed=0 of=8' \
		'bench ring panes diagram Add Rectangle pressed=true a=Line tool=Rect active=true keyboard=true' \
		'bench ring panes beside diagram greyed=0 of=18' \
		'bench ring panes beside diagram Highlighter pressed=true a=Highlighter tool=Rect active=true keyboard=true' \
		'bench ring panes split ring-a.pdf*=true ring-b.pdf=true ring.drawio=true' \
		'bench ring panes restored ring-a.pdf*=true ring-b.pdf=true ring.drawio=true'
}

# A finger's selection drag shows the loupe above the line under it, kept to that line however the
# finger wobbles, sharp once its band has landed and on the screen at the view's top and its left
# edge, a pen's too and a mouse's not, through the view's own path and through XTEST. The handles
# it leaves move either end out and back to where it was, under a finger and an XTEST mouse, and
# a mouse's selection, a key and the keyboard leaving put them away. An XTEST mouse's drag held at
# the view's bottom edge scrolls on, its selection running from the text pressed to the second
# page (DESIGN.md, PDF).
drill_pdf_loupe() {
	test -e "$pdfium" || { echo "SKIPPED the PDF loupe drill: no libpdfium"; return 0; }
	launch 150 ACCENT_BENCH_PDF=loupe >"$dir/loupe"
	for want in \
		'read shown=true ' \
		'touch step=5 shown=true .* above=true .* on_screen=true .* selected="The loupe' \
		'sharp shown=true .* source_scale=2 ' \
		'lifted none selected="The loupe.* handles=start=(' \
		'grip end took=true' \
		'grip end step=1 dx=60 shown=true .* source_scale=2 ' \
		'grip start took=true' \
		'grip start step=1 dx=60 shown=true ' \
		'xtest_grip grown=true' \
		'heading shown=true .* above=false .* on_screen=true ' \
		'edge shown=true .* on_screen=true ' \
		'pen shown=true .* handles=start=(' \
		'key gone=true' \
		'focus_out up=true gone=true' \
		'mouse none .* handles=none' \
		'xtest_mouse none selected="The loupe.* handles=none' \
		'xtest_mouse changed=true' \
		'xtest_edge reached=true kept=true' \
		'dense shown=true .* source_scale=2 '; do
		grep -q "^bench loupe $want" "$dir/loupe" || { cat "$dir/loupe"; return 1; }
	done
	lines=$(sed -n 's/^bench loupe touch .* source=([^,]*,\([^,]*\),.*/\1/p' "$dir/loupe" | sort -u | wc -l)
	test "$lines" -eq 1 || { cat "$dir/loupe"; return 1; }
	# Out, the end's handle grows the selection past where it ended and the start's takes it in
	# from where it began, the other end staying; back, each leaves it as it found it.
	kept=$(sed -n 's/^bench loupe lifted .* selected="\(.*\)" handles=.*/\1/p' "$dir/loupe")
	sel() { sed -n "s/^bench loupe grip $1 step=$2 .* selected=\"\(.*\)\" handles=.*/\1/p" "$dir/loupe"; }
	grown=$(sel end 1) shrunk=$(sel start 1)
	case $grown in "$kept"?*) ;; *) cat "$dir/loupe"; return 1 ;; esac
	case $kept in ?*"$shrunk") test -n "$shrunk" ;; *) false ;; esac || { cat "$dir/loupe"; return 1; }
	test "$(sel end 3)" = "$kept" && test "$(sel start 3)" = "$kept" || { cat "$dir/loupe"; return 1; }
}

# A PDF drawn on in one tab while it is open in a window of its own too: that window's tab reads the
# file again without a frame of its pages or its thumbnail strip other than sharp, only the stroke's
# tile and its page's stand-in come out different, and a page it held out of reach is drawn afresh
# once it is gone to after a zoom; a tab on an alias of the file reads it again too (DESIGN.md, PDF).
drill_pdf_reread() {
	test -e "$pdfium" || { echo "SKIPPED the PDF reread drill: no libpdfium"; return 0; }
	launch 90 ACCENT_BENCH_PDF=reread >"$dir/reread"
	has "$dir/reread" \
		'bench pdf reread first read=true view_unsharp_frames=0 strip_unsharp_frames=0' \
		'bench pdf reread first changed tiles=["0:0,0"] stand_ins=[0]' \
		'bench pdf reread alias read=true' \
		'bench pdf reread last read=true view_unsharp_frames=0 strip_unsharp_frames=0' \
		'bench pdf reread last changed tiles=[] stand_ins=[3]' \
		'bench pdf reread gone_to changed tiles=["3:0,0"]'
}

# A note's link to a PDF's page, the PDF open in two windows of its own: with Follow Links into Other
# Windows on, a real Ctrl+click lands in the more recently active of them and so does the preview's
# link, off it opens in the note's window, and on again a window with the PDF open keeps the link
# (DESIGN.md, Preferences).
drill_link_window() {
	test -e "$pdfium" || { echo "SKIPPED the link window drill: no libpdfium"; return 0; }
	launch 90 ACCENT_BENCH_PDF=windows >"$dir/link-window"
	has "$dir/link-window" \
		'bench pdf windows start pages=vault:-,older:0,newer:0 active=vault order=vault,newer,older' \
		'bench pdf windows on pages=vault:-,older:0,newer:2 active=newer order=newer,vault,older' \
		'bench pdf windows preview pages=vault:-,older:1,newer:2 active=older order=older,vault,newer' \
		'bench pdf windows off pages=vault:2,older:1,newer:2 active=vault order=vault,older,newer' \
		'bench pdf windows here pages=vault:3,older:1,newer:2 active=vault order=vault,older,newer'
}

# The fixture form's fields as the tab reads them, the pointer and the tooltip over each, its check
# box and radio buttons clicked and undone, a text field typed into at 100 % and 200 %, left by
# Escape and undone, a combo box's and a list box's options picked from their lists, Tab through
# every field and Space on one, and the form reset from the palette and by its button, each
# undone, against the file; then on a page turned by /Rotate and shown from a box whose corner is
# not 0 0, the editors of text fields turned a quarter, a half and three quarters opened where
# each is drawn, turned over it and filled, and a check box ticked where it is drawn (DESIGN.md,
# PDF Forms).
drill_pdf_form() {
	test -e "$pdfium" || { echo "SKIPPED the PDF form drill: no libpdfium"; return 0; }
	launch 90 ACCENT_BENCH_PDF=form >"$dir/form"
	has "$dir/form" \
		'bench form fields page=0 count=13 name:text address:multiline person.email:text agree:check size:radio size:radio code:comb amount:text(read-only) country:combo fruit:list secret:password reset:button sign:signature' \
		'bench form cursor name=text address=text person.email=text agree=pointer size=pointer size=pointer code=text amount=default country=pointer fruit=pointer secret=default reset=pointer sign=default' \
		'bench form tips name="Your name" secret="Accent does not store passwords"' \
		'bench form ticked name="Ada" agree=true size=false size=true amount="12.50" country=[fr] fruit=[Apple,Cherry]' \
		'bench form picked name="Ada" agree=true size=true size=false amount="12.50" country=[fr] fruit=[Apple,Cherry]' \
		'bench form undone name="Ada" agree=true size=false size=true amount="12.50" country=[fr] fruit=[Apple,Cherry]' \
		'bench form editing open over=Some(true) size=12.0 focus=true' \
		'bench form typed closed name="Ada Lovelace" agree=true size=false size=true amount="12.50" country=[fr] fruit=[Apple,Cherry]' \
		'bench form zoomed open over=Some(true) size=12.0 focus=true' \
		'bench form escaped closed name="Ada Lovelace" agree=true size=false size=true amount="12.50" country=[fr] fruit=[Apple,Cherry]' \
		'bench form typed_undone name="Ada" agree=true size=false size=true amount="12.50" country=[fr] fruit=[Apple,Cherry]' \
		'bench form choosing open=true rows=3' \
		'bench form chose open=false name="Ada" agree=true size=false size=true amount="12.50" country=[it] fruit=[Apple,Cherry]' \
		'bench form ticked_list name="Ada" agree=true size=false size=true amount="12.50" country=[it] fruit=[Apple,Banana,Cherry]' \
		'bench form list_undone name="Ada" agree=true size=false size=true amount="12.50" country=[it] fruit=[Apple,Cherry]' \
		'bench form spaced name="Ada" agree=false size=false size=true amount="12.50" country=[it] fruit=[Apple,Cherry]' \
		'bench form tabbed name person.email address agree size size code country fruit reset address size -' \
		'bench form reset agree=false size=false size=false country=[] fruit=[]' \
		'bench form reset_undone name="Ada" agree=false size=false size=true amount="12.50" country=[it] fruit=[Apple,Cherry]' \
		'bench form pressed agree=false size=false size=false country=[] fruit=[]' \
		'bench form pressed_undone name="Ada" agree=false size=false size=true amount="12.50" country=[it] fruit=[Apple,Cherry]' \
		'bench form returned closed' \
		'bench form turned turned turn=90 rect=200,10,230,250 over=Some((true, true))' \
		'bench form turned up turn=270 rect=60,10,90,250 over=Some((true, true))' \
		'bench form turned flipped turn=180 rect=20,260,180,290 over=Some((true, true))' \
		'bench form turned typed turned="turned" tick=false up="up" flipped="flipped"' \
		'bench form turned ticked turned="turned" tick=true up="up" flipped="flipped"'
}

# On a page turned by /Rotate and shown from a box whose corner is not 0 0, its line selected by a
# drag, and a pen stroke and a typed text each in the file where the pointer put them and drawn
# there by pdfium (DESIGN.md, PDF).
drill_pdf_turned() {
	test -e "$pdfium" || { echo "SKIPPED the turned PDF drill: no libpdfium"; return 0; }
	launch 60 ACCENT_BENCH_PDF=turned >"$dir/turned"
	has "$dir/turned" \
		'bench turned selected="Hello"' \
		'bench turned stroke under=true drawn=true' \
		'bench turned typed under=true drawn=true'
}

# On a PDF, through XTEST, a double click selects a word, a drag on from one grows by words, a
# triple click selects the line and a fourth press starts over, as GTK's text view does, and a
# double click takes what a note's does on `isn't`, `a,b` and `beta_gamma`; Ctrl+F takes a word
# double-clicked, leaves the query alone over two lines and over one typed in the bar, and takes a
# line over an open bar; Ctrl+Shift+F takes a line to Search; the readout says it is searching
# until the page has been, Match Whole Word ends a word where a buffer's `\b` does, a match is
# marked a line of the font high, and with the bar put away F3 and Shift+F3 step on from the match
# it left shown, which a click on the page lets go of; the window draws a match and the current one
# in the colours a note's editor paints them in, light and dark, and dims the current one on a page
# left white under the dark theme. Then over a presented note a double click selects a word of the
# preview and of a table cell, and Ctrl+F takes the preview's selection rather than its hidden
# editor's and the cell's, which Ctrl+Shift+F takes too, a diagram label's being edited and a
# notebook output's. Last a double and a triple click on a link follow it and select nothing where
# it led (DESIGN.md, PDF and Find bar).
drill_pdf_words() {
	test -e "$pdfium" || { echo "SKIPPED the PDF words drill: no libpdfium"; return 0; }
	launch 120 ACCENT_BENCH_PDF=words >"$dir/words"
	has "$dir/words" \
		'bench words double selected="beta_gamma"' \
		'bench words double_drag selected="alpha beta_gamma delta"' \
		'bench words triple selected="second line here"' \
		'bench words fourth selected=""' \
		'bench words find seeded query="delta" readout="1 of 1"' \
		'bench words find lines selected_lines=2 query="delta"' \
		'bench words find open query="alpha beta_gamma delta, e.g. done"' \
		'bench words find typed query="beta"' \
		'bench words escape open=false on_page=true' \
		'bench words search seeded "second line here"' \
		'bench words searching first="Searching…" then="No results"' \
		'bench words whole x="1 of 1"' \
		'bench words closed open=false next="3 of 8" previous="2 of 8" kept=8' \
		'bench words clicked painted=false' \
		'bench words preview double selected=Some("gamma")' \
		'bench words preview seeded query="gamma"' \
		'bench words cell double selected=Some("psi")' \
		'bench words cell seeded query="psi"' \
		'bench words cell search Some("omega")' \
		'bench words diagram seeded query="eta"' \
		'bench words notebook seeded query="lambda"' \
		'bench words link double page=2 selected="" triple page=2 selected="" after="delta"'
	# The page's own word rule is held. The note's double click beside it is GTK's and Pango's, whose
	# word breaks differ between releases (Fedora 44 selects nothing on `a,b`), so it is only printed.
	grep -qx 'bench words rule isn .* pdf="isn"' "$dir/words" &&
		grep -qx 'bench words rule a,b .* pdf="a"' "$dir/words" &&
		grep -qx 'bench words rule beta_ .* pdf="beta_gamma"' "$dir/words" &&
		grep -q '^bench words mark line_high=true ' "$dir/words" &&
		grep -q '^bench words colour light other=true current=true ' "$dir/words" &&
		grep -q '^bench words colour dark other=true current=true ' "$dir/words" &&
		grep -q '^bench words colour plain dimmed=true ' "$dir/words" || { cat "$dir/words"; return 1; }
}

# Its shells are real, so under a scratch HOME, running `true`, `false`, `pwd` and `sleep`.
drill_commands() {
	export HOME="$dir/home" SHELL=/bin/sh
	mkdir "$HOME"
	launch 60 ACCENT_BENCH_COMMANDS=run >"$dir/commands"
	launch 60 ACCENT_BENCH_COMMANDS=open >>"$dir/commands"
	sleep 3
	launch 60 ACCENT_BENCH_COMMANDS=back >>"$dir/commands"
	launch 60 ACCENT_BENCH_COMMANDS=prefs >>"$dir/commands"
	expect commands commands
}

# Its shells are real, so under a scratch HOME, and its editor is build-aux/fake-editor.sh alone,
# linked in as `nano` and `kak` ahead of the system's on the login shell's PATH.
drill_editor() {
	export HOME="$dir/home" SHELL=/bin/sh
	mkdir -p "$HOME/bin"
	ln -s "$repo/build-aux/fake-editor.sh" "$HOME/bin/nano"
	ln -s "$repo/build-aux/fake-editor.sh" "$HOME/bin/kak"
	# shellcheck disable=SC2016 # expanded by the login shell
	echo 'PATH="$HOME/bin:$PATH"' >"$HOME/.profile"
	launch 60 ACCENT_BENCH_EDITOR=prefs >"$dir/editor"
	launch 90 ACCENT_BENCH_EDITOR=open >>"$dir/editor"
	launch 90 ACCENT_BENCH_EDITOR=keys ACCENT_FAKE_EDITOR=keys >>"$dir/editor"
	for step in accent line panes tasks hold back; do
		launch 60 ACCENT_BENCH_EDITOR=$step >>"$dir/editor"
	done
	# The holder has to end here, or the second `back` finds its editor still held (starts=1).
	fuser -sk "$TMPDIR/accent-$(id -u)/hold-3.lock" ||
		{ echo "the editor drill could not end the shell holder: is fuser (psmisc) installed?"; return 1; }
	sleep 1
	launch 60 ACCENT_BENCH_EDITOR=back >>"$dir/editor"
	fuser -k "$TMPDIR/accent-$(id -u)/hold-3.lock" >/dev/null 2>&1 || true
	expect editor editor
}

# A shell's paths lit under the pointer and opened by Ctrl+click through XTEST. The shell is real,
# so under a scratch HOME, and `sh` reports no folder (no OSC 7), so the holder is asked for it.
drill_terminal_links() {
	export HOME="$dir/home" SHELL=/bin/sh
	mkdir "$HOME"
	launch 60 ACCENT_BENCH_LINKS=1 >"$dir/links"
	fuser -k "$TMPDIR/accent-$(id -u)/hold-3.lock" >/dev/null 2>&1 || true
	expect links links
}

# A shell's output back after its holder ended as a logout ends it, by SIGTERM (plain `fuser -k`
# is SIGKILL, which no holder hears), and none kept once Restore Terminal Output is off. The
# shell is real, so under a scratch HOME.
drill_terminal_restore() {
	export HOME="$dir/home" SHELL=/bin/sh
	mkdir "$HOME" "$XDG_CONFIG_HOME/accent"
	lock="$TMPDIR/accent-$(id -u)/hold-3.lock" kept="$XDG_STATE_HOME/accent/terminals"
	echo 'restore_terminal_output = true' >"$XDG_CONFIG_HOME/accent/config.toml"
	launch 60 ACCENT_BENCH_HOLD=open >"$dir/restore"
	fuser -sk -TERM "$lock"
	sleep 1
	[ "$(stat -c %a "$kept" "$kept"/*)" = "$(printf '700\n600')" ] || { ls -la "$kept"; return 1; }
	launch 60 ACCENT_BENCH_HOLD=back >>"$dir/restore"
	grep -q '^bench hold back .* replayed=true restored=true ' "$dir/restore" || { cat "$dir/restore"; return 1; }
	has "$dir/restore" 'bench hold held=0 kept=0'
	echo 'restore_terminal_output = false' >"$XDG_CONFIG_HOME/accent/config.toml"
	launch 60 ACCENT_BENCH_HOLD=open >>"$dir/restore"
	fuser -sk -TERM "$lock"
	sleep 1
	[ ! -e "$kept" ] || { ls -la "$kept"; return 1; }
	launch 60 ACCENT_BENCH_HOLD=back >>"$dir/restore"
	grep -q '^bench hold back .* replayed=false restored=false ' "$dir/restore" || { cat "$dir/restore"; return 1; }
	fuser -k "$lock" >/dev/null 2>&1 || true
}

# Every match on screen painted, and over the word emphasis, in the column the keyboard is in and
# nowhere else, wherever a comparison or a staged change is scrolled to.
drill_find_compare() {
	launch 60 ACCENT_BENCH_FIND=compare >"$dir/find-compare"
	awk '/^bench find compare case=/ { n++; split($5, s, "="); split($6, p, "="); split($7, t, "=")
		if (s[2] == 0 || p[2] != s[2] || t[2] != s[2] || $8 != "elsewhere=0" || $9 != "readout=true") bad = 1 }
		END { exit !(n == 9 && !bad) }' "$dir/find-compare" || { cat "$dir/find-compare"; return 1; }
}

# A key the find bar's box binds, typed in the same burst as the Ctrl+F that slides the bar in, so
# it lands before the box is on screen, does what it does in a box on screen.
drill_find_keys() {
	launch 60 ACCENT_BENCH_FIND=keys >"$dir/find-keys"
	has "$dir/find-keys" \
		'bench find keys BackSpace query= kept=true' \
		'bench find keys Delete query= kept=true' \
		'bench find keys Left query=xalpha kept=true' \
		'bench find keys ctrl+v query=pasted kept=true'
}

# The vault a repository: note.md committed twice, and untracked.md a row in Changes, which a
# drill waits for.
history_repo() {
	note() { awk -v at="$1" 'BEGIN { for (i = 1; i <= 80; i++) print (i % at ? "Line " i : "Changed " i) ".\n" }'; }
	commit() { git -C "$vault" -c user.name=drill -c user.email=drill@invalid -c commit.gpgsign=false commit -qam "$1"; }
	git -C "$vault" init -q
	note 1000 >"$vault/note.md"
	git -C "$vault" add note.md
	commit one
	note 30 >"$vault/note.md"
	commit two
	echo "# Untracked" >"$vault/untracked.md"
}

# A file from the history, Show Changes let go, shows the commit's version alone from the line the
# comparison had at its top, and the comparison again once it is pressed, and the palette's Show
# Changes lets it go again.
drill_history_file() {
	history_repo
	launch 60 ACCENT_BENCH_COMPARE=row:commit:note.md >"$dir/history-file"
	grep -Eqx 'bench compare_row alone offered=true shown=true text=true top=([0-9]+)->\1' "$dir/history-file" ||
		{ cat "$dir/history-file"; return 1; }
	has "$dir/history-file" 'bench compare_row alone pressed shown=false down=true' \
		'bench compare_row alone action listed=true ran=true shown=true state=Some(false)'
	# A notebook's version alone is shown in the notebook viewer, read only.
	nb() { printf '{"cells": [{"cell_type": "markdown", "metadata": {}, "source": ["# Title"]}, {"cell_type": "code", "execution_count": null, "metadata": {}, "outputs": [], "source": ["x = %s"]}], "metadata": {}, "nbformat": 4, "nbformat_minor": 5}\n' "$1" >"$vault/nb.ipynb"; }
	nb 1
	git -C "$vault" add nb.ipynb
	commit nb-one
	nb 2
	commit nb-two
	launch 60 ACCENT_BENCH_COMPARE=row:commit:nb.ipynb >"$dir/history-notebook"
	has "$dir/history-notebook" 'bench compare_row alone notebook cells=2 rewritable=false found=true'
}

# The vault a repository of one diagram, d.drawio, committed twice and changed again in the working
# tree, and its copy d.xml, a diagram by its text alone. The second commit moves `a`, relabels `b`,
# removes `c`, adds `d`, widens Page-1, renames Page-2 and adds Page-3; the working tree fills `a`.
diagram_repo() {
	shape() { printf '<mxCell id="%s" value="%s" style="%s" parent="1" vertex="1"><mxGeometry x="%s" y="%s" width="60" height="40" as="geometry"/></mxCell>' "$@"; }
	page() { printf '<diagram id="%s" name="%s"><mxGraphModel %s><root><mxCell id="0"/><mxCell id="1" parent="0"/>%s</root></mxGraphModel></diagram>' "$1" "$2" "${4-}" "$3"; }
	edge='<mxCell id="e" parent="1" source="a" target="b" edge="1"><mxGeometry relative="1" as="geometry"/></mxCell>'
	write() { printf '<mxfile>%s</mxfile>\n' "$*" | tee "$vault/d.xml" >"$vault/d.drawio"; }
	commit() { git -C "$vault" -c user.name=drill -c user.email=drill@invalid -c commit.gpgsign=false commit -qam "$1"; }
	git -C "$vault" init -q
	write "$(page p1 Page-1 "$(shape a A '' 10 10)$(shape b B '' 100 10)$edge$(shape c C '' 200 10)")" \
		"$(page p2 Page-2 "$(shape x X '' 10 10)")"
	git -C "$vault" add d.drawio d.xml
	commit one
	wide='pageWidth="1000"'
	write "$(page p1 Page-1 "$(shape a A '' 10 60)$(shape b Bee '' 100 10)$edge$(shape d D '' 300 10)" "$wide")" \
		"$(page p2 Overview "$(shape x X '' 10 10)")" "$(page p3 Page-3 "$(shape y Y '' 10 10)")"
	commit two
	write "$(page p1 Page-1 "$(shape a A 'fillColor=#ffcc00;' 10 60)$(shape b Bee '' 100 10)$edge$(shape d D '' 300 10)" "$wide")" \
		"$(page p2 Overview "$(shape x X '' 10 10)")" "$(page p3 Page-3 "$(shape y Y '' 10 10)")"
}

# A diagram's comparison opens on its drawing, the new version marked with what was added and
# changed on the first page with changes, and flips to the old one marked with what was removed
# and changed, keeping its zoom and place though the page was widened. `o`, `n` and `p` on the
# canvas and Next Change step through the changes top to bottom, flipping to the version that
# holds each, on to the next page with any and round. Show Changes let go leaves the commit's
# drawing alone and unmarked, Show Drawing let go the XML comparison, built only then, and the
# working tree's row of a diagram opens a comparison too, an `.xml`'s once its text has said it is
# one, its deleted file drawn as the old version alone (DESIGN.md, Comparison). An `.xml`'s whose
# first read fails says so in the file's own tab, which, kept, shows the diagram once Retry has
# drawn the comparison in a tab of its own, and kept, a working tree's comparison comes back drawn
# after a restart, an `.xml`'s too.
drill_compare_drawing() {
	diagram_repo
	launch 60 ACCENT_BENCH_COMPARE=drawing:d.drawio >"$dir/drawing"
	launch 60 ACCENT_BENCH_COMPARE=drawing:worktree:d.drawio >>"$dir/drawing"
	launch 60 ACCENT_BENCH_FAIL_GIT_READ=1 ACCENT_BENCH_COMPARE=drawing:retry:d.xml >"$dir/drawing-retry"
	has "$dir/drawing-retry" 'bench compare_drawing failed in=Some("d.xml")' \
		'bench compare_drawing retried drawn=Some(true) file=Some("diagram") failed=false toasts=0'
	launch 60 ACCENT_BENCH_COMPARE=drawing:worktree:d.xml >"$dir/drawing-xml"
	worktree='bench compare_drawing worktree doc=diff toasts=0 counts=+0-0~1'
	deleted='bench compare_drawing deleted page=0 counts=+0-4~0 side=old marks=4 current=- flip=true note=""'
	has "$dir/drawing-xml" "$worktree" "$deleted"
	launch 60 ACCENT_BENCH_COMPARE=drawing:kept:d.drawio,d.xml >"$dir/drawing-kept"
	launch 60 ACCENT_BENCH_COMPARE=drawing:back:d.drawio,d.xml >>"$dir/drawing-kept"
	for side in kept back; do
		for rel in d.drawio d.xml; do
			has "$dir/drawing-kept" "bench compare_drawing $side diff:worktree:$rel drawn=Some(true)"
		done
	done
	first='page=0 counts=+1-1~2' note='note="Page settings changed"' last='page=2 counts=+1-0~0'
	has "$dir/drawing" \
		"bench compare_drawing opened $first side=new marks=3 current=- flip=true $note" \
		'bench compare_drawing pages ["Page-1 +1 −1 ~2", "Page-2 → Overview", "Page-3 (added)"]' \
		"bench compare_drawing old listed=true $first side=old marks=3 current=- flip=true $note kept=true" \
		"bench compare_drawing key o $first side=old marks=3 current=- flip=true $note" \
		"bench compare_drawing key o $first side=new marks=3 current=- flip=true $note" \
		"bench compare_drawing key n $first side=new marks=3 current=b flip=true $note" \
		"bench compare_drawing key p $last side=new marks=1 current=y flip=true note=\"\"" \
		"bench compare_drawing next $first side=new marks=3 current=b flip=true $note" \
		"bench compare_drawing next $first side=old marks=3 current=c flip=true $note" \
		"bench compare_drawing next $first side=new marks=3 current=d flip=true $note" \
		"bench compare_drawing next $first side=new marks=3 current=a flip=true $note" \
		"bench compare_drawing next $last side=new marks=1 current=y flip=true note=\"\"" \
		"bench compare_drawing alone $first side=new marks=0 current=b flip=false note=\"\"" \
		"bench compare_drawing again $first side=new marks=3 current=b flip=true $note" \
		'bench compare_drawing text built=false' 'bench compare_drawing text built=true' \
		'bench compare_drawing xml listed=true drawing=Some(false) finder=true next=false' \
		'bench compare_drawing drawing again=Some(true) finder=false' \
		"$worktree" "$deleted"
}

# The Git pane on a slow link, each git call held 40 ms: a Stage, an Unstage, a Commit, a Sync and
# a branch switch hold the pane until the refresh after them shows what they did, a Stage pressed
# while an older refresh is on its way included, and a Commit pressed the moment a Stage lets go
# commits what was staged. A pick of a repository never picked shows its history's bar until its
# rows come. The status bar's branch is its first control, and is dimmed with "Fetching…" while the
# background fetch runs, and the fetch on opening has found the upstream's commit. The vault a
# repository of 210 commits, one behind its upstream, with a branch `other`, and a second
# repository in it, for a pick.
drill_git_refresh() {
	for r in "$vault" "$vault/inner"; do
		git init -q -b main "$r"
		git -C "$r" config user.name drill
		git -C "$r" config user.email drill@invalid
		git -C "$r" config commit.gpgsign false
	done
	for f in note other; do echo "# $f" >"$vault/$f.md"; echo "# $f" >"$vault/inner/$f.md"; done
	git -C "$vault/inner" add -A
	git -C "$vault/inner" commit -qm one
	git -C "$vault" add note.md other.md
	git -C "$vault" commit -qm one
	for i in $(seq 2 210); do echo "$i" >>"$vault/other.md"; git -C "$vault" commit -qam "$i"; done
	git -C "$vault" branch other HEAD~2
	git clone -q --bare "$vault" "$dir/origin.git"
	git -C "$vault" remote add origin "$dir/origin.git"
	git -C "$vault" fetch -q origin
	git -C "$vault" branch -q -u origin/main
	git clone -q "$dir/origin.git" "$dir/peer"
	echo upstream >"$dir/peer/up.md"
	git -C "$dir/peer" add up.md
	git -C "$dir/peer" -c user.name=drill -c user.email=drill@invalid -c commit.gpgsign=false commit -qm up
	git -C "$dir/peer" push -q origin main
	launch 120 ACCENT_BENCH_SLOW_GIT=40 ACCENT_BENCH_GIT=refresh:note.md,other.md >"$dir/git-refresh"
	if grep -Eq '^bench git_refresh .*(ms=timeout|stale=[1-9]|bare=[1-9])' "$dir/git-refresh" ||
		[ "$(grep -c '^bench git_refresh .* stale=0 bare=0$' "$dir/git-refresh")" -ne 18 ]; then
		cat "$dir/git-refresh"
		return 1
	fi
	has "$dir/git-refresh" 'bench git_refresh stage_commit committed=note.md' \
		'bench git_bar opened first=true fetching=false tip=Sync counts=↓1' \
		'bench git_bar fetch first=true fetching=true tip=Fetching…' \
		'bench git_bar fetched first=true fetching=false tip=Sync'
}

# A history whose first `git log` fails, as one over a link that drops does, says so in its place
# with Retry and no toast, and Retry brings its rows.
drill_git_log_failed() {
	history_repo
	launch 60 ACCENT_BENCH_FAIL_GIT_LOG=1 ACCENT_BENCH_GIT=log_failed >"$dir/git-log-failed"
	has "$dir/git-log-failed" \
		'bench git_log_failed why="the host did not answer." rows=0 toasted=false' \
		'bench git_log_failed retried failure=None rows=true'
}

# On a slow host, each read held 800 ms, a Git row's tab is up before git answers and shows the
# loading page: one of its own for a file from the history, which opens with its unchanged runs
# hidden as a quick one does, and the file's own for a change in the working tree. The first read
# of each fails, which the tab says with Retry and no toast, Retry comparing again. The commit's
# row goes first, the second launch restoring its tab on the loading page.
drill_compare_loading() {
	history_repo
	export ACCENT_BENCH_SLOW_READ=800 ACCENT_BENCH_FAIL_GIT_READ=1
	launch 60 ACCENT_BENCH_COMPARE=row:commit:note.md >"$dir/compare-loading"
	launch 60 ACCENT_BENCH_COMPARE=row:untracked.md >>"$dir/compare-loading"
	has "$dir/compare-loading" 'bench compare_row at_once file=None diff=Some("diff/loading")' \
		'bench compare_row failed file=None diff=Some("diff/failed") retry=true toasts=0' \
		'bench compare_row restored Some("diff/loading")' \
		'bench compare_row at_once file=Some("loading/loading") diff=None' \
		'bench compare_row failed file=Some("loading/failed") diff=None retry=true toasts=0'
	grep -Eq '^bench compare_row opened key=.* hidden=[1-9]' "$dir/compare-loading" &&
		grep -q '^bench compare_row opened rel="untracked.md"' "$dir/compare-loading" ||
		{ cat "$dir/compare-loading"; return 1; }
}

# A view let go of while a window still has it as its focus, as a window keeps one that left it
# until its next frame: told it lost the keyboard after that, it has to be whole still (a GTK
# critical otherwise, which `compare_loading` met on a slow runner).
drill_compare_released() {
	launch 30 ACCENT_BENCH_COMPARE=released >"$dir/compare-released"
	has "$dir/compare-released" 'bench compare_released focused=true released=true'
}

drill_preview() {
	launch 60 ACCENT_BENCH_PREVIEW=render >"$dir/preview"
	expect preview preview
}

drill_saved() {
	launch 60 ACCENT_BENCH_PREVIEW=saved >"$dir/saved"
	expect saved "preview saved"
}

# Each kind of task box clicked in a preview through XTEST: beside its note, alone, presented.
drill_tasks() {
	launch 90 ACCENT_BENCH_PREVIEW=tasks >"$dir/tasks"
	expect tasks tasks
}

# A notebook's and a diagram's saves and reloads, a fresh tab a case. An answer to the conflict
# dialog holds the main loop for no write, so its `held_ms` stays under a second and is left out
# of what is compared.
drill_answer_doc() {
	launch 180 ACCENT_BENCH_ANSWER=doc:answer.ipynb,answer.drawio >"$dir/answer-doc.out"
	sed -n 's/.* held_ms=\([0-9]*\).*/\1/p' "$dir/answer-doc.out" | awk '$1 >= 1000 { bad = 1 } END { exit bad }' ||
		{ cat "$dir/answer-doc.out"; return 1; }
	sed 's/ held_ms=[0-9]*//' "$dir/answer-doc.out" >"$dir/answer-doc"
	expect answer-doc "answer doc"
}

# A note from a template with two stops, as a window's first tab, whose caret has to be on screen:
# a snippet pushed into a view before its first size left it past the end of a short note in about
# half the runs.
drill_template() {
	mkdir "$vault/Templates"
	cat >"$vault/Templates/Meta.md" <<'EOF'
---
accent-target: Meta.md
tags: {{cursor}}
aliases: {{cursor}}
---
EOF
	launch 60 ACCENT_BENCH_TEMPLATE=open >"$dir/template"
	has "$dir/template" "bench template_caret Meta.md on_screen=true"
}

# A command for each template that names a target, picked, given a chord and pressed, then gone
# with its template while its chord stays stored. Loose names none, so it has no command.
drill_template_commands() {
	mkdir "$vault/Templates"
	cat >"$vault/Templates/Meta.md" <<'EOF'
---
accent-target: Meta.md
---
# Meta
EOF
	cat >"$vault/Templates/Inbox Note.md" <<'EOF'
---
accent-target: Inbox/{{title}}.md
---
# {{title}}
EOF
	echo "# Loose" >"$vault/Templates/Loose.md"
	launch 60 ACCENT_BENCH_TEMPLATE=commands >"$dir/template-commands"
	has "$dir/template-commands" \
		'bench template_commands rows=[("New Inbox Note", "win.new-template-Templates-2fInbox-20Note.md"), ("New Meta", "win.new-template-Templates-2fMeta.md")]' \
		'bench template_commands run made=true used=None' \
		'bench template_commands chord opened=true made=true' \
		'bench template_commands deleted gone=true rows=[("New Meta", "win.new-template-Templates-2fMeta.md")] stored=true front=Some("Meta.md")' \
		'bench template_commands restored accels=Some([])'
}

# An open note renamed to other extensions: the same tab while it stays the same kind of page, its
# place in the bar otherwise.
drill_retype() {
	printf '# Retype\n\nSome text.\n' >"$vault/retype.md"
	echo "# Other" >"$vault/other.md"
	launch 60 ACCENT_BENCH_RETYPE=1 >"$dir/retype"
	has "$dir/retype" \
		'bench retype retype.org doc=text flavour=Some(Note(Org)) language=Some("org") same=true undo=true at=Some(0)' \
		'bench retype retype.txt doc=text flavour=Some(Code) language=Some("text") same=false undo=false at=Some(0)' \
		'bench retype retype.py doc=text flavour=Some(Code) language=Some("python3") same=true undo=true at=Some(0)' \
		'bench retype retype.png doc=image flavour=None language=None same=false undo=false at=Some(0)'
}

# A diagram's pages turned by real wheel notches: pulled off their edge while edited, turned at the
# third notch, a spin turning a page every third, and a presented one turned by a notch (DESIGN.md,
# Diagram).
drill_diagram_spring() {
	launch 60 ACCENT_BENCH_DIAGRAM_NAV=spring:spring.drawio >"$dir/spring"
	has "$dir/spring" \
		'bench nav spring one notch page=1 pull=21 rested=0' \
		'bench nav spring two notches page=1 pull=43 rested=0' \
		'bench nav spring three notches page=2 pull=43 rested=0' \
		'bench nav spring a spin of six page=4 pull=43 rested=0' \
		'bench nav spring one notch up page=4 pull=-21 rested=0' \
		'bench nav spring presented one notch page=5 pull=0'
}

# A steady wheel reading on through a diagram's pages: fitted ones edited a page every third notch,
# at 120 ms a notch and at 450 ms, the page springing back between, presented ones a page a notch,
# pages taller than the view scrolled through and turned at each edge, down and up, and Alt paging
# them a notch a page onto each one's top at the zoom it was at (DESIGN.md, Diagram).
drill_diagram_steady() {
	launch 90 ACCENT_BENCH_DIAGRAM_NAV=steady:steady.drawio >"$dir/steady"
	has "$dir/steady" \
		'bench nav steady fitted nine at 120 ms pages=1>2>3>4 pull=0' \
		'bench nav steady fitted nine at 450 ms pages=1>2>3>4 pull=0' \
		'bench nav steady presented four at 120 ms pages=1>2>3>4>5 pull=0' \
		'bench nav steady tall down twenty-eight at 120 ms pages=1>2>3 pull=0' \
		'bench nav steady tall up twenty-eight at 120 ms pages=4>3>2 pull=0' \
		'bench nav steady tall alt down three at 120 ms pages=1>2>3>4 pull=0' \
		'bench nav steady alt down page=4 zoom=1.00 on_top=true' \
		'bench nav steady tall alt up three at 120 ms pages=4>3>2>1 pull=0' \
		'bench nav steady alt up page=1 zoom=1.00 on_top=true'
}

# A diagram's labels found in the find bar through its pages and round, every hit on the page
# painted in the editor's match colours while the bar is up, by a regular expression and not by
# one that does not compile, a page gone to from Go to Diagram Page…, and F3 and
# Shift+F3 stepping on with the bar put away (DESIGN.md, Find bar).
drill_diagram_find() {
	launch 60 ACCENT_BENCH_DIAGRAM_NAV=find:find.drawio >"$dir/find"
	has "$dir/find" \
		'bench nav find alpha readout="1 of 2" page=1 selected=["a"]' \
		'bench nav find painted hit=true other=false' \
		'bench nav find next readout="2 of 2" page=2 selected=["c"]' \
		'bench nav find round readout="1 of 2" page=1 selected=["a"]' \
		'bench nav find regex readout="1 of 1" page=1 selected=["b"]' \
		'bench nav find invalid readout="Invalid pattern" page=1 selected=["b"]' \
		'bench nav find go to page 3 readout="" page=3 selected=[]' \
		'bench nav find closed next readout="2 of 2" page=2 selected=["c"]' \
		'bench nav find painted closed=false' \
		'bench nav find closed previous readout="1 of 2" page=1 selected=["a"]' \
		'bench nav find painted dark=true readable=true'
}

# A diagram's links shown with Ctrl held and followed by a click on that popover or on a presented
# page, Ctrl+click and a plain click while editing selecting, and the popover of a link near each
# corner of the pane inside it, below a link at the top and above one at the foot, as is one
# whose thumbnail of a page taller than the pane is cut to the room and centred above its wider
# caption (DESIGN.md, Diagram). Last a presented click opens the note a link names beside the
# diagram, not the one of that name at the root (Preferences).
drill_diagram_links() {
	launch 60 ACCENT_BENCH_DIAGRAM_NAV=links:d/links.drawio >"$dir/links"
	has "$dir/links" \
		'bench nav link preview=Some("https://example.org/")' \
		'bench nav link ctrl-click page=1 selected=["go"]' \
		'bench nav link popover page=2 selected=[]' \
		'bench nav link click page=2 selected=["back"]' \
		'bench nav link presented click page=1 selected=[]' \
		'bench nav link corner top-left side=Bottom inside=true' \
		'bench nav link corner top-right side=Bottom inside=true' \
		'bench nav link corner bottom-left side=Top inside=true' \
		'bench nav link corner bottom-right side=Top inside=true' \
		'bench nav link tall inside=true' \
		'bench nav link tall centred=true' \
		'bench nav link file opened=Some("d/linked.md")'
}

# A diagram's picture named by a path, read beside it in the vault, on the canvas and in a note's
# embed, with no web banner, and drawn again in both as its file changes, goes and comes back.
drill_diagram_file_picture() {
	mkdir -p "$vault/d/pics"
	echo iVBORw0KGgoAAAANSUhEUgAAAAQAAAAECAIAAAAmkwkpAAAAEElEQVR4nGP4z8AARwzEcQCukw/x0F8jngAAAABJRU5ErkJggg== |
		base64 -d >"$vault/d/pics/red.png"
	launch 60 ACCENT_BENCH_DIAGRAM=web:d/pic.drawio:pics/red.png >"$dir/file_picture"
	has "$dir/file_picture" \
		'bench diagram web opened banner=false allowed=false pixel=Some([255, 0, 0]) downloaded=false' \
		'bench diagram web embed pictures=1' \
		'bench diagram web changed banner=false allowed=false pixel=Some([0, 0, 255]) downloaded=false' \
		'bench diagram web changed embed pictures=1 new=true' \
		'bench diagram web removed banner=false allowed=false pixel=Some([255, 255, 255]) downloaded=false' \
		'bench diagram web removed embed pictures=0 new=true' \
		'bench diagram web added banner=false allowed=false pixel=Some([255, 0, 0]) downloaded=false' \
		'bench diagram web added embed pictures=1 new=true'
}

# The same of a diagram outside the vault, whose picture's folder no vault's watcher sees.
drill_diagram_loose_picture() {
	mkdir -p "$dir/loose/pics"
	echo iVBORw0KGgoAAAANSUhEUgAAAAQAAAAECAIAAAAmkwkpAAAAEElEQVR4nGP4z8AARwzEcQCukw/x0F8jngAAAABJRU5ErkJggg== |
		base64 -d >"$dir/loose/pics/red.png"
	launch 60 "ACCENT_BENCH_DIAGRAM=web:$dir/loose/pic.drawio:pics/red.png" >"$dir/loose_picture"
	has "$dir/loose_picture" \
		'bench diagram web opened banner=false allowed=false pixel=Some([255, 0, 0]) downloaded=false' \
		'bench diagram web embed pictures=1' \
		'bench diagram web changed banner=false allowed=false pixel=Some([0, 0, 255]) downloaded=false' \
		'bench diagram web changed embed pictures=1 new=true' \
		'bench diagram web removed banner=false allowed=false pixel=Some([255, 255, 255]) downloaded=false' \
		'bench diagram web removed embed pictures=0 new=true' \
		'bench diagram web added banner=false allowed=false pixel=Some([255, 0, 0]) downloaded=false' \
		'bench diagram web added embed pictures=1 new=true'
}

# A page `accent --export` shrinks to a pixel a unit for `accent-cli mcp`, its 1 wide line on
# whole pixels of that and a line 0 wide drawn a tenth of a pixel wide, as draw.io draws them
# (DESIGN.md, Diagram).
drill_diagram_render() {
	launch 60 ACCENT_BENCH_DIAGRAM=render >"$dir/render"
	has "$dir/render" 'bench diagram render size=102x1568 line=[255, 0, 255] hairline=true'
}

# `accent --export` of a diagram of two pages: a PDF of both beside it, an SVG of its first page
# named after the page, its second as a PNG at most 64 px wide, the same from stdin to stdout, and
# a page it does not have refused. Then a note as HTML with its picture, found beside it and from
# the root of the vault `--vault` names, and as a PDF, and a notebook as a PDF, its PNG refused.
drill_export() {
	cat >"$vault/two.drawio" <<'EOF'
<mxfile><diagram name="First" id="1"><mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/>
<mxCell id="a" value="One" vertex="1" parent="1"><mxGeometry x="10" y="10" width="80" height="40" as="geometry"/></mxCell>
</root></mxGraphModel></diagram><diagram name="Second" id="2"><mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/>
<mxCell id="b" vertex="1" parent="1"><mxGeometry width="300" height="100" as="geometry"/></mxCell>
</root></mxGraphModel></diagram></mxfile>
EOF
	timeout 60 "$accent" --export "$vault/two.drawio"
	timeout 60 "$accent" --export "$vault/two.drawio" --format svg
	timeout 60 "$accent" --export "$vault/two.drawio" --page 2 --max-size 64 -o "$dir/second.png"
	timeout 60 "$accent" --export - --format png --page 2 --max-size 64 <"$vault/two.drawio" >"$dir/piped.png"
	if timeout 60 "$accent" --export "$vault/two.drawio" --page 3 -o "$dir/third.png" 2>"$dir/third"; then
		echo "page 3 of 2 exported"
		return 1
	fi
	has "$dir/third" "accent: cannot export $vault/two.drawio: there is no page 3, of 2"
	grep -q '<svg' "$vault/two-First.svg"
	cmp "$dir/second.png" "$dir/piped.png"
	# A PNG's width, the first four bytes after its signature and its header's length and name.
	test "$(od -An -tu1 -j16 -N4 "$dir/second.png" | tr -s ' ')" = " 0 0 0 64"
	if command -v pdfinfo >/dev/null; then
		pdfinfo "$vault/two.pdf" | grep -qx 'Pages: *2'
	else
		echo "SKIPPED the PDF's page count: no pdfinfo"
	fi
	cp "$repo/docs/guide/social-preview.png" "$vault/a.png"
	printf '# Note\n\n![a](a.png)\n' >"$vault/note.md"
	mkdir "$vault/sub"
	printf '# Deep\n\n![[a.png]]\n' >"$vault/sub/deep.md"
	timeout 60 "$accent" --export "$vault/note.md"
	timeout 60 "$accent" --export "$vault/sub/deep.md" --vault "$vault"
	grep -q ' src="data:image/png;base64,' "$vault/note.html"
	grep -q ' src="data:image/png;base64,' "$vault/sub/deep.html"
	timeout 60 "$accent" --export "$vault/note.md" --format pdf
	timeout 60 "$accent" --export "$vault/sub/deep.md" --vault "$vault" -o "$dir/deep.pdf"
	if command -v pdfinfo >/dev/null; then
		pdfinfo "$vault/note.pdf" | grep -qx 'Pages: *1'
		pdfinfo "$dir/deep.pdf" | grep -qx 'Title: *Deep'
	else
		head -c 5 "$vault/note.pdf" | grep -qx '%PDF-'
	fi
	printf '%s\n' '{"cells": [{"cell_type": "markdown", "metadata": {}, "source": ["# Book"]},
		{"cell_type": "code", "execution_count": 1, "metadata": {}, "source": ["print(42)"],
		"outputs": [{"name": "stdout", "output_type": "stream", "text": ["42\n"]}]}],
		"metadata": {}, "nbformat": 4, "nbformat_minor": 5}' >"$vault/book.ipynb"
	timeout 60 "$accent" --export "$vault/book.ipynb" --format pdf
	if command -v pdfinfo >/dev/null; then
		pdfinfo "$vault/book.pdf" | grep -qx 'Title: *book'
	else
		head -c 5 "$vault/book.pdf" | grep -qx '%PDF-'
	fi
	if timeout 60 "$accent" --export "$vault/book.ipynb" --format png 2>"$dir/png"; then
		echo "a notebook exported as a PNG"
		return 1
	fi
	has "$dir/png" "accent: cannot export $vault/book.ipynb: a notebook exports as HTML or PDF"
}

# A note's sheet, the page its PDF is typeset from, written as its preview is: block by block the
# same text, objects and tags but where paper differs by design, and its code in paper's colours
# under a dark theme too, the screen's left as they were.
drill_paper_sheet() {
	launch 90 ACCENT_BENCH_PAPER=sheet:paper-drill.md >"$dir/sheet"
	grep -q '^bench paper sheet blocks=[0-9]*/[0-9]* same=[0-9]* by_design=1 differ=\[\]$' "$dir/sheet" || { cat "$dir/sheet"; return 1; }
	grep -q '^bench paper sheet looks=[1-9][0-9]* paper_same=true screen_kept=true screen_differs=true$' "$dir/sheet" || { cat "$dir/sheet"; return 1; }
}

# Each fixture's PDF as Export as PDF… writes it, read back with pdfium: as many pages as were
# placed, every glyph inside the text's box, every character typeset in order, its links, outline
# and title, no rule of the paginator's broken and no tag the typesetter does not read; a link into
# the vault and a tag in the accent as an external link is, but with no PDF link over them; then
# Export as PDF… through the window, its line counting the pages, and its toast. On A4, as the
# locale's paper differs from host to host.
drill_paper() {
	test -e "$pdfium" || { echo "SKIPPED the paper drill: no libpdfium"; return 0; }
	mkdir -p "$XDG_CONFIG_HOME/accent"
	echo 'paper_size = "a4"' >"$XDG_CONFIG_HOME/accent/config.toml"
	launch 180 ACCENT_BENCH_PAPER=fixtures: >"$dir/paper"
	grep '^bench paper counts' "$dir/paper"
	has "$dir/paper" \
		'bench paper check rel="paper-drill.md" pages=true contained=true conserved=true links=true outline=true breaks=[] tags=[] title=true' \
		'bench paper check rel="paper-drill.org" pages=true contained=true conserved=true links=true outline=true breaks=[] tags=[] title=true' \
		'bench paper colours "external link"=accent+link "Other note"=accent "#papertag"=accent "Cell note"=accent "#celltag"=accent "footnote"=ink' \
		'bench paper export pages=true seen=["Exporting paper-drill.pdf…", "Exporting paper-drill.pdf… n/m pages", ""] said=Some("Exported paper-drill.pdf")'
}

# A notebook's PDF through its tab's Export as PDF…, read back with pdfium: core's analysis fixture's
# markdown, code and every kind of output it holds on paper, its pictures as pictures, its inline
# formula in its place on the line, and its execution counts and raw cell left out (DESIGN.md,
# Notebook).
drill_notebook_paper() {
	test -e "$pdfium" || { echo "SKIPPED the notebook paper drill: no libpdfium"; return 0; }
	mkdir -p "$vault/Notebooks" "$XDG_CONFIG_HOME/accent"
	cp "$repo/crates/core/tests/fixtures/notebook/analysis.ipynb" "$vault/Notebooks/"
	echo 'paper_size = "a4"' >"$XDG_CONFIG_HOME/accent/config.toml"
	launch 120 ACCENT_BENCH_NOTEBOOK_PAPER=Notebooks/analysis.ipynb >"$dir/notebook-paper"
	grep '^bench notebook_paper time' "$dir/notebook-paper"
	has "$dir/notebook-paper" \
		'bench notebook_paper rel="Notebooks/analysis.ipynb" pages=true title=true outline=["Readout analysis"] rasters=2 missing=[] stray=[] formula=true said=Some("Exported Notebooks_analysis.ipynb.pdf")'
}

# A picture in a diagram's PDF as pdfium draws it at 72, 99, 150 and 300 dpi, with no seam around
# its box darker than the paper.
drill_diagram_edges() {
	test -e "$pdfium" || { echo "SKIPPED the picture edges drill: no libpdfium"; return 0; }
	launch 60 ACCENT_BENCH_DIAGRAM=edges >"$dir/edges"
	has "$dir/edges" 'bench diagram edges drawn=true seams=[0, 0, 0, 0]'
}

# A diagram's PDF as pdfium reads its outline: a bookmark for each page, in order, named as the
# Outline lists it, an unnamed one "Page 2".
drill_diagram_outline() {
	test -e "$pdfium" || { echo "SKIPPED the diagram outline drill: no libpdfium"; return 0; }
	launch 60 ACCENT_BENCH_DIAGRAM=outline >"$dir/outline"
	has "$dir/outline" 'bench diagram outline [(0, "Grüße", Some(0)), (0, "Page 2", Some(1)), (0, "Plan (v2) \\ draft", Some(2)), (0, "图表 ∑ 🚀", Some(3))]'
}

# What real clicks and bands select among a diagram's groups, as draw.io selects, a drag moving
# only what is selected, and how the groups fit what they hold (DESIGN.md, Diagram).
drill_diagram_select() {
	launch 60 ACCENT_BENCH_DIAGRAM=select:select.drawio >"$dir/select"
	has "$dir/select" \
		'bench diagram select band over g ["g", "c", "d"]' \
		'bench diagram select band over c1 ["c1"]' \
		'bench diagram select click c ["g"]' \
		'bench diagram select click c again ["c"]' \
		'bench diagram select click sibling d ["d"]' \
		'bench diagram select click c1 ["G"]' \
		'bench diagram select click c1 again ["g1"]' \
		'bench diagram select click c1 a third time ["c1"]' \
		'bench diagram select click cousin d1 ["g2"]' \
		'bench diagram select click c again moving 2 px ["c"]' \
		'bench diagram select click inside g between its shapes ["c", "d"]' \
		'bench diagram select band from inside g over c2 and d1 ["c2", "d1"]' \
		'bench diagram select first click p1 ["p"]' \
		'bench diagram select first click t1 ["t1"]' \
		'bench diagram select first click xl ["xl"]' \
		'bench diagram select click t1 again ["tb"]' \
		'bench diagram select tb frame (300.0, 280.0, 200.0, 60.0)' \
		'bench diagram select click t1 a third time ["t1"]' \
		'bench diagram select band from lane p over p1 ["p1"]' \
		'bench diagram select band from p moved=false history=(false, false)' \
		'bench diagram select ctrl band from lane p over p1 ["s1", "p1"]' \
		'bench diagram select click s2 moving 4 px []' \
		'bench diagram select click s2 moving 2 px ["s2"]' \
		'bench diagram select cursor s2=Some("move") p1=None' \
		'bench diagram select drag selected s2 unmoved_before=true s2=Some((600.0, 160.0)) history=(true, false)' \
		'bench diagram select drag c of selected g ["g"]' \
		'bench diagram select drag c of selected g g=Some((40.0, 80.0))' \
		'bench diagram select undone true' \
		'bench diagram select select all ["g", "c", "d", "G", "g1", "c1", "c2", "g2", "d1", "d2", "p", "p1", "tb", "t1", "t2", "s1", "s2", "x", "xl"]' \
		'bench diagram select open inside g Some("g")' \
		'bench diagram select paste inside g [Some("g")] open=Some("g")' \
		'bench diagram select paste outside [Some("1")] open=None' \
		'bench diagram select fit move c g=Some("0,40,240,100") c=Some("0,40,80,60") d=Some("160,0,80,60")' \
		'bench diagram select fit delete d g=Some("0,50,130,90") c=Some("0,30,80,60") d=None' \
		'bench diagram select fit delete the rest g=None c=None d=None' \
		'bench diagram select fit move tb tb=Some("0,0,0,0") t1=Some("320,280,80,60")' \
		'bench diagram select fit resize G G=Some("40,160,660,90") g2=Some("360,0,300,90") d2=Some("180,0,120,90")'
}

# An arrow's waypoints added from the canvas's menu, taken away by a double click on their handle and
# by the menu's Remove Waypoint, and cleared from a shape the arrow is on, each one undo step; the
# arrow turned round by the menu's Reverse Arrow, saved and read back running from b to a; an
# elbow turned the other way by a double click on its handle, as one step, and the label a double
# click elsewhere on the arrow opens; a resize with Shift held keeping the box's proportions; a band held on the fitted sheet's corner
# scrolling nothing; and a move held at the canvas's bottom edge scrolling on past where the canvas
# ended and landing there (DESIGN.md, Diagram).
drill_diagram_handles() {
	launch 60 ACCENT_BENCH_DIAGRAM=handles:handles.drawio >"$dir/handles"
	has "$dir/handles" \
		'bench diagram handles menu line ["Add Waypoint", "Clear Waypoints"] picked=true' \
		'bench diagram handles added points=[(250.0, 130.0)] history=(true, false)' \
		'bench diagram handles double clicked points=[] history=(true, false)' \
		'bench diagram handles undone points=[(250.0, 130.0)] history=(true, true)' \
		'bench diagram handles menu waypoint ["Remove Waypoint", "Clear Waypoints"] picked=true' \
		'bench diagram handles removed points=[] history=(true, false)' \
		'bench diagram handles menu shape ["Clear Waypoints"] picked=true' \
		'bench diagram handles cleared points=[] history=(true, false)' \
		'bench diagram handles reversed offered=true picked=true saved=true ends=Some((Some("b"), Some("a"))) route=[(400.0, 130.0), (180.0, 130.0)] history=(true, false)' \
		'bench diagram handles flipped (Some("vertical"), None)' \
		'bench diagram handles flip undone (None, None)' \
		'bench diagram handles elbow label Some("w")' \
		'bench diagram handles shift resize s=Some("100,300,120,90")' \
		'bench diagram handles corner scrolled=false' \
		'bench diagram handles edge beyond_canvas=true under_pointer=true'
}

# The Shape tool through real input: its ring button and slot, the grid the slot opens on the shape
# picked, the arrow keys moving through it and on from one palette's grid to the next, Escape
# keeping the pick and Return taking another, a drag drawing it in its palette entry's style, a
# Basic shape clicked in the grid, and a click dropping it at its entry's size (DESIGN.md, Diagram).
drill_shape_tool() {
	launch 60 ACCENT_BENCH_DIAGRAM=shape:shape.drawio >"$dir/shape"
	has "$dir/shape" \
		'bench shape ring tool=Shape slot=Diamond checked=true' \
		'bench shape grid open=true general=20 selected=["Diamond"] focus=Some("Diamond")' \
		'bench shape right focus=Some("Parallelogram") selected=["Parallelogram"]' \
		'bench shape escape open=false slot=Diamond config=Diamond tool=Shape keyboard=true' \
		'bench shape return open=false slot=Triangle config=Triangle tool=Shape keyboard=true' \
		'bench shape drawn title=Triangle size=80x80 match=true style=triangle;whiteSpace=wrap;html=1;shapeInside=1; tool=Select' \
		'bench shape click open=false slot=Diagonal Rounded Rectangle config=Diagonal Rounded Rectangle tool=Shape keyboard=true' \
		'bench shape Home palette=Basic focus=Partial Rectangle' \
		'bench shape Up palette=General focus=And' \
		'bench shape Down palette=Basic focus=Partial Rectangle' \
		'bench shape dropped title=Diagonal Rounded Rectangle size=100x60 match=true style=verticalLabelPosition=bottom;verticalAlign=top;html=1;shape=mxgraph.basic.diag_round_rect;dx=6;whiteSpace=wrap; tool=Select'
	# How many Basic shapes show changes as more are ported.
	grep -q '^bench shape basic shown=[0-9]* diagonal=true$' "$dir/shape" || { cat "$dir/shape"; return 1; }
}

# The style editor: Edit Style's tab of a cell's style, what is typed reaching the cell after the
# pause, a name on its way to a key waiting for its `=` and a named style a key starts with for the
# caret to leave its line, the diagram's Undo showing in the tab, completion, the star's state, Save and the session
# leaving no trace of it, and the tab closing with its cell and with its diagram (DESIGN.md,
# Diagram).
drill_diagram_style() {
	launch 60 ACCENT_BENCH_DIAGRAM=style:style.drawio >"$dir/style"
	has "$dir/style" \
		'bench diagram style star Some(("non-starred-symbolic", "Set Default Style for rectangles"))' \
		'bench diagram style opened title="A (style.drawio)" front=true language=drawio-style text="rounded=1\nwhiteSpace=wrap\nhtml=1\nfillColor=#dae8fc\nstrokeColor=#6c8ebf"' \
		'bench diagram style complete "fil" rows=["fillColor", "fillOpacity"]' \
		'bench diagram style complete "shape=ell" rows=["ellipse", "doubleEllipse"]' \
		'bench diagram style untouched a=Some("rounded=1;whiteSpace=wrap;html=1;fillColor=#dae8fc;strokeColor=#6c8ebf;") history=(false, false)' \
		'bench diagram style half typed a=Some("rounded=1;whiteSpace=wrap;html=1;fillColor=#dae8fc;strokeColor=#6c8ebf;") history=(false, false)' \
		'bench diagram style keyed a=Some("rounded=1;whiteSpace=wrap;html=1;fillColor=#dae8fc;strokeColor=#6c8ebf;dashed=1;") history=(true, false)' \
		'bench diagram style keyed undone a=Some("rounded=1;whiteSpace=wrap;html=1;fillColor=#dae8fc;strokeColor=#6c8ebf;")' \
		'bench diagram style named paused a=Some("rounded=1;whiteSpace=wrap;html=1;fillColor=#dae8fc;strokeColor=#6c8ebf;")' \
		'bench diagram style named keyed a=Some("rounded=1;whiteSpace=wrap;html=1;fillColor=#dae8fc;strokeColor=#6c8ebf;labelPosition=left;") history=(true, false)' \
		'bench diagram style named returned a=Some("rounded=1;whiteSpace=wrap;html=1;fillColor=#dae8fc;strokeColor=#6c8ebf;label;")' \
		'bench diagram style named left a=Some("rounded=1;whiteSpace=wrap;html=1;fillColor=#dae8fc;strokeColor=#6c8ebf;label;")' \
		'bench diagram style typing a=Some("rounded=1;whiteSpace=wrap;html=1;fillColor=#dae8fc;strokeColor=#6c8ebf;")' \
		'bench diagram style applied a=Some("rounded=1;whiteSpace=wrap;html=1;fillColor=#dae8fc;strokeColor=#6c8ebf;shadow=1;") history=(true, false)' \
		'bench diagram style undone text="rounded=1\nwhiteSpace=wrap\nhtml=1\nfillColor=#dae8fc\nstrokeColor=#6c8ebf"' \
		'bench diagram style again editors=1 front=true' \
		'bench diagram style set Some(("starred-symbolic", "Clear Default Style for rectangles"))' \
		'bench diagram style cleared Some(("non-starred-symbolic", "Set Default Style for rectangles"))' \
		'bench diagram style undo_clear Some(("starred-symbolic", "Clear Default Style for rectangles"))' \
		'bench diagram style deleted editors=0' \
		'bench diagram style typed "shape=" rows=["label", "rectangle"]' \
		'bench diagram style saved a=Some("rounded=1;whiteSpace=wrap;html=1;fillColor=#dae8fc;strokeColor=#6c8ebf;shadow=1;") files=0 session=false' \
		'bench diagram style closed editors=0 written=true'
}

# The Properties pane on the sample by XTEST: a width typed for two shapes, Show Grid's switch
# following the palette and clicked, X typed shown on the canvas as it is typed and landing with
# Return as one step, the keyboard passing through a shape's X and Y and a free line end's
# writing nothing, and Reverse Arrow shown for an arrow alone, turning it round as one step
# (DESIGN.md, Diagram).
drill_diagram_props() {
	launch 120 ACCENT_BENCH_DIAGRAM=props:props.drawio >"$dir/props"
	has "$dir/props" \
		'bench diagram props many typed f=Some(Rect { x: 100.0, y: 380.0, w: 170.0, h: 80.0 }) m=Some(Rect { x: 100.0, y: 300.0, w: 170.0, h: 30.0 })' \
		'bench diagram props grid off=(Some(false), false)' \
		'bench diagram props grid palette=(Some(true), true)' \
		'bench diagram props grid clicked=(Some(false), false)' \
		'bench diagram props live typed held=Some("Resize { id: \"m\", rect: Rect { x: 333.0, y: 300.0, w: 80.0, h: 30.0 }, alone: false }") model=Some(Rect { x: 130.0, y: 300.0, w: 80.0, h: 30.0 })' \
		'bench diagram props live entered held=None model=Some(Rect { x: 333.0, y: 300.0, w: 80.0, h: 30.0 })' \
		'bench diagram props live typed_undone=true' \
		'bench diagram props passed through rows=[Some("100"), Some("299.53"), Some("80.25"), Some("30")] kept=true' \
		'bench diagram props passed through undone=true' \
		'bench diagram props ends passed through rows=[Some("600"), Some("100"), Some("700.13"), Some("150.38")] kept=true' \
		'bench diagram props ends passed through undone=true' \
		'bench diagram props reverse arrow=Some("Position") reversed=Some((Some("b"), Some("a"))) undone=Some((Some("a"), Some("b"))) text=None'
}

# Ctrl+V with a browser's HTML on the clipboard, and Paste as Plain Text, in a note (beside its code
# block, table and front matter too), an org note, a code tab, a note renamed between markdown and
# org, a notebook's cells and a diagram; the same HTML dropped on a note, an org note and a code
# tab.
drill_paste() {
	printf -- '---\ntitle: Note\n---\n\n# Note\n\nbefore\n\n```text\ncode\n```\n\n| a | b |\n| --- | --- |\n| 1 | 2 |\n\nend\n' >"$vault/paste.md"
	echo "* Org" >"$vault/paste.org"
	echo "x = 1" >"$vault/paste.py"
	printf -- '# Drop\n\n```text\ncode\n```\n\ntext\n' >"$vault/drop.md"
	printf '* Drop\n\ntext\n' >"$vault/drop.org"
	cat >"$vault/paste.ipynb" <<'EOF'
{"cells": [{"cell_type": "markdown", "metadata": {}, "source": ["Notes\n"]},
 {"cell_type": "code", "execution_count": null, "metadata": {}, "outputs": [], "source": ["x = 1\n"]}],
 "metadata": {}, "nbformat": 4, "nbformat_minor": 5}
EOF
	cat >"$vault/paste.drawio" <<'EOF'
<mxfile><diagram id="p" name="Page-1"><mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/></root></mxGraphModel></diagram></mxfile>
EOF
	launch 90 ACCENT_BENCH_PASTE=1 >"$dir/paste"
	expect paste paste
}

# The page and line numbers the Outline's rows and thumbnails show under the real pointer, on a PDF,
# a diagram and a note the drill writes, a row's laid over its title on the row's own colour
# (DESIGN.md, Outline).
drill_outline_hover() {
	test -e "$pdfium" || { echo "SKIPPED the Outline hover drill: no libpdfium"; return 0; }
	launch 90 ACCENT_BENCH_OUTLINE=hover >"$dir/outline-hover"
	long='"A title that runs on well past the width of the sidebar"'
	has "$dir/outline-hover" \
		'bench outline hover hover.pdf thumb page=2 number=Some("2") corner=true prepared=true' \
		'bench outline hover hover.pdf row="Introduction" hovered=true number=Some("2") drawn=true matched=true kept=true' \
		"bench outline hover hover.pdf row=$long hovered=true number=Some(\"3\") drawn=true matched=true kept=true" \
		'bench outline hover hover.pdf away thumb=Some(None) row="Introduction" drawn=Some(false) left_matched=Some(true)' \
		'bench outline hover hover.drawio thumb page=2 number=Some("2") corner=true prepared=true' \
		'bench outline hover hover.drawio row="First" hovered=true number=Some("1") drawn=true matched=true kept=true' \
		"bench outline hover hover.drawio row=$long hovered=true number=Some(\"2\") drawn=true matched=true kept=true" \
		'bench outline hover hover.drawio away thumb=Some(None) row="First" drawn=Some(false) left_matched=Some(true)' \
		'bench outline hover hover.md row="Short" hovered=true number=Some("5") drawn=true matched=true kept=true' \
		"bench outline hover hover.md row=$long hovered=true number=Some(\"9\") drawn=true matched=true kept=true" \
		'bench outline hover parked row="Short" hovered=true number=Some("6") drawn=true matched=true' \
		"bench outline hover spliced numbers=[(\"Added\", Some(\"1\")), (\"Hover\", Some(\"3\")), (\"Short\", Some(\"7\")), ($long, Some(\"11\"))]" \
		'bench outline hover hover.md away thumb=None row="Short" drawn=Some(false) left_matched=Some(true)'
}

# A note's caret line kept out from under its sticky heading after a key typed with the caret above
# the view, with the heading up then or only once the caret's line is at the top, Up onto the line
# under the heading and a held Up past the top of the view, with GTK's scroll animations off and
# on, the held Up clear on every frame while they are off. Page Up keeps the caret where it was on
# screen, and an edit not typed leaves the view where it was (DESIGN.md, Editor).
drill_sticky() {
	launch 90 ACCENT_BENCH_STICKY=1 >"$dir/sticky"
	for animate in false true; do
		for case in typed unpinned up held; do
			grep -q "^bench sticky $case animate=$animate .*clear=true " "$dir/sticky" ||
				{ cat "$dir/sticky"; return 1; }
		done
	done
	grep -q '^bench sticky held animate=false hidden=0 ' "$dir/sticky" &&
		grep -q '^bench sticky unpinned animate=false before=false ' "$dir/sticky" &&
		grep -q '^bench sticky page moved=true kept=true ' "$dir/sticky" &&
		grep -qx 'bench sticky edit scrolled=false' "$dir/sticky" || { cat "$dir/sticky"; return 1; }
}

# A zoom while the view still coasts from a fling, whose offset GTK writes every frame in the pixels
# of the zoom it began at: each kept what it keeps, by a pinch, Ctrl+wheel and the chord alike
# (DESIGN.md, Zoom).
drill_coast() {
	launch 120 ACCENT_BENCH_COAST=1 >"$dir/coast"
	for case in 'diagram pinch' 'diagram wheel' 'diagram chord' 'image pinch' 'image wheel' \
		'image chord' 'notebook wheel' 'notebook chord' 'note wheel' 'note chord' 'preview wheel' \
		'preview chord'; do
		grep -q "^bench coast $case coasting=true zoomed=true kept=true " "$dir/coast" ||
			{ cat "$dir/coast"; return 1; }
	done
}

# One Alt notch of the real wheel scrolls a screenful, as far as Page Down does, in each scroller
# the reader meets, within the pixel a list rounds: a note, its preview, a code file, a notebook,
# the Files tree with Daily open, the switcher's list and Preferences (DESIGN.md, Motion). Each
# file is long enough that the notch has a screenful to go.
drill_wheel() {
	awk 'BEGIN { for (i = 1; i <= 300; i++) print "Line " i " of a note that runs on for screens.\n" }' >"$vault/note.md"
	awk 'BEGIN { for (i = 1; i <= 300; i++) print "x" i " = " i }' >"$vault/code.py"
	awk 'BEGIN { printf "{\"cells\": ["
		for (i = 1; i <= 60; i++) printf "%s{\"cell_type\": \"markdown\", \"metadata\": {}, \"source\": [\"Cell %d\\n\"]}", (i > 1 ? ", " : ""), i
		print "], \"metadata\": {}, \"nbformat\": 4, \"nbformat_minor\": 5}" }' >"$vault/cells.ipynb"
	mkdir "$vault/Daily"
	for i in $(seq 10 70); do echo "# Day $i" >"$vault/Daily/day-$i.md"; done
	launch 240 ACCENT_BENCH_WHEEL=note.md,code.py,cells.ipynb >"$dir/wheel"
	for name in editor preview code.py cells.ipynb files palette preferences; do
		awk -v name="$name" '/^bench wheel / && $3 == name && $4 == "alt" {
				split($5, moved, "="); split($6, expected, "="); d = moved[2] - expected[2]
				lines++; held += expected[2] > 0 && d <= 1 && d >= -1 }
			END { exit !(lines == 1 && held == 1) }' "$dir/wheel" || { cat "$dir/wheel"; return 1; }
	done
}

# The vault's root in each sort, with a folder left open staying open. Each file's creation time
# is the order it was written in, c, a then B, apart by more than a coarse clock's tick.
# Presentation's laser pointer over a presented diagram, PDF and note, put up and away by a real
# `L`: a drag's stroke held, fading, brought back by a press and gone, the document under it
# neither turning its page nor selecting, the pointer the laser's dot until it goes or the pointer
# rests, which keys leave as it is, a tail behind the moving dot but none behind a press, and `l` typed into the find bar and a code tab there, where
# the palette's Laser Pointer puts it up and its dot outlasts a key typed (DESIGN.md, Views).
drill_laser() {
	test -e "$pdfium" || { echo "SKIPPED the laser drill: no libpdfium"; return 0; }
	launch 90 ACCENT_BENCH_CHROME=laser >"$dir/laser"
	for kind in diagram pdf note; do
		has "$dir/laser" \
			"bench laser $kind on=true" \
			"bench laser $kind drawing strokes=1 strength=full marked=true" \
			"bench laser $kind held strokes=1 strength=full marked=true" \
			"bench laser $kind fading strokes=1 strength=fading" \
			"bench laser $kind again strokes=2 strength=full marked=true" \
			"bench laser $kind gone strokes=0 strength=none marked=false" \
			"bench laser $kind trail drawing=0 moved=true stopped=true" \
			"bench laser $kind off on=false"
	done
	has "$dir/laser" \
		'bench laser diagram kept=true page=1 selected=[]' \
		'bench laser diagram clicked page=2 selected=[]' \
		'bench laser pdf kept=true page=Some("Page 1 of 1")' \
		'bench laser note kept=true scrollY=0 selected=Some(false)' \
		'bench laser diagram cursor rest=dot moved=dot off=default' \
		'bench laser pdf cursor rest=dot moved=dot off=text' \
		'bench laser pdf idle rested=none keyed=none moved=dot' \
		'bench laser note cursor rest=dot moved=dot off=text' \
		'bench laser find query="l" on=false' \
		'bench laser find closed on=true' \
		'bench laser left presenting=false on=false' \
		'bench laser code text=Some("x = 1l\n") on=false' \
		'bench laser code palette on=true' \
		'bench laser code cursor typed=dot moved=dot' \
		'bench laser button before shown=true on=true active=true' \
		'bench laser button pressed shown=true on=false active=false' \
		'bench laser button again shown=true on=true active=true' \
		'bench laser code left on=false' \
		'bench laser button left shown=false on=false active=false'
}

# The keys that turn a presented diagram's page and a presented PDF's, each previous-page key
# mirroring its next-page one, on a deck of pages fitted shorter than half the view too, which a
# turn has to go on from at the top and the status bar names while presenting, reading naming the
# page under the middle. That deck read at Fit Height ends at its last page's bottom, and
# presenting it shows each page alone and centred, the wheel, Up, Down, Page Up and Page Down
# turning it too, while the page at the top stays there on the way in and out, and Go to Page
# closed by Return or Escape, the laser up or not, leaves the keyboard on the page, as Escape in the
# sidebar's search does, presentation staying on (DESIGN.md, Find bar, Status bar, Views and Zoom).
drill_paging() {
	test -e "$pdfium" || { echo "SKIPPED the paging drill: no libpdfium"; return 0; }
	launch 120 ACCENT_BENCH_CHROME=paging >"$dir/paging"
	for kind in diagram pdf; do
		has "$dir/paging" \
			"bench paging $kind Right 2>3" "bench paging $kind Left 2>1" \
			"bench paging $kind space 2>3" "bench paging $kind shift+space 2>1" \
			"bench paging $kind n 2>3" "bench paging $kind p 2>1" \
			"bench paging $kind End 2>3" "bench paging $kind Home 2>1" \
			"bench paging $kind goto Return 1>3" "bench paging $kind goto Escape 1>2" \
			"bench paging $kind goto laser 1>3 on=false" \
			"bench paging $kind goto sidebar 1>2 presenting=true sidebar=false"
	done
	has "$dir/paging" \
		'bench paging diagram Page_Down 2>3' 'bench paging diagram Page_Up 2>1' \
		'bench paging wide range reading top=3 room=false status="Page 4 of 8"' \
		'bench paging wide reading Right 3>4 status="Page 5 of 8"' \
		'bench paging wide range presented top=3 room=false status="Page 3 of 8"' \
		'bench paging wide alone presented page=3 centred=true beside=0' \
		'bench paging wide Right 3>4 status="Page 4 of 8"' \
		'bench paging wide Left 3>2 status="Page 2 of 8"' \
		'bench paging wide space 3>4 status="Page 4 of 8"' \
		'bench paging wide shift+space 3>2 status="Page 2 of 8"' \
		'bench paging wide n 3>4 status="Page 4 of 8"' \
		'bench paging wide p 3>2 status="Page 2 of 8"' \
		'bench paging wide End 3>8 status="Page 8 of 8"' \
		'bench paging wide Home 3>1 status="Page 1 of 8"' \
		'bench paging wide end 8 "Page 8 of 8" Left 7 "Page 7 of 8"' \
		'bench paging wide notch_down 3>4 status="Page 4 of 8"' \
		'bench paging wide alone notch_down page=4 centred=true beside=0' \
		'bench paging wide notch_up 3>2 status="Page 2 of 8"' \
		'bench paging wide alone notch_up page=2 centred=true beside=0' \
		'bench paging wide Down 3>4 status="Page 4 of 8"' \
		'bench paging wide alone Down page=4 centred=true beside=0' \
		'bench paging wide Up 3>2 status="Page 2 of 8"' \
		'bench paging wide alone Up page=2 centred=true beside=0' \
		'bench paging wide Page_Down 3>4 status="Page 4 of 8"' \
		'bench paging wide alone Page_Down page=4 centred=true beside=0' \
		'bench paging wide Page_Up 3>2 status="Page 2 of 8"' \
		'bench paging wide alone Page_Up page=2 centred=true beside=0' \
		'bench paging wide range left top=3 room=false status="Page 4 of 8"'
}

drill_sort() {
	mkdir "$vault/Alpha" "$vault/beta"
	for f in c a B beta/inner; do
		echo "# $f" >"$vault/$f.md"
		sleep 0.1
	done
	touch -m -d @3000 "$vault/a.md"
	touch -m -d @1000 "$vault/B.md"
	touch -m -d @2000 "$vault/c.md"
	touch -m -d @500 "$vault/Alpha"
	touch -m -d @4000 "$vault/beta"
	launch 60 ACCENT_BENCH_SORT=1 >"$dir/sort"
	has "$dir/sort" \
		'bench sort name-asc ["Alpha", "beta", "a.md", "B.md", "c.md"] open=true' \
		'bench sort name-desc ["beta", "Alpha", "c.md", "B.md", "a.md"] open=true' \
		'bench sort modified-new ["Alpha", "beta", "a.md", "c.md", "B.md"] open=true' \
		'bench sort modified-old ["Alpha", "beta", "B.md", "c.md", "a.md"] open=true' \
		'bench sort created-new ["Alpha", "beta", "B.md", "a.md", "c.md"] open=true' \
		'bench sort created-old ["Alpha", "beta", "c.md", "a.md", "B.md"] open=true' \
		'bench sort among ["beta", "a.md", "c.md", "B.md", "Alpha"] open=true' \
		'bench sort session modified-new'
}

# Where the keyboard is after each way Sort Files used to keep it: the window coming up, Files shown
# by Ctrl+Shift+E from the Search box, the Sort menu closed by Escape and by an item, opened by its
# action, and the Git pane hidden while in front; then the window coming up on the note it left.
drill_sort_focus() {
	echo "# Note" >"$vault/note.md"
	git -C "$vault" init -q
	launch 60 ACCENT_BENCH_SORT=focus >"$dir/sort-focus"
	launch 60 ACCENT_BENCH_SORT=startup >>"$dir/sort-focus"
	has "$dir/sort-focus" \
		'bench sort focus startup none' \
		'bench sort focus search sidebar:GtkText' \
		'bench sort focus pane-files tree files=true' \
		'bench sort focus opened menu' \
		'bench sort focus escape document' \
		'bench sort focus item document sort=name-desc' \
		'bench sort focus action menu' \
		'bench sort focus action-escape document' \
		'bench sort focus git-hidden tree files=true' \
		'bench sort focus restored document'
}

# Links in the root, Show Hidden Files on: one to nothing marked, an editor's lock never listed
# (one there from the start and one made while open), a dot-named link to a file outside listed,
# and a link into the vault listed beside the file it names, dimmed with a link after its name,
# the index holding the file once; then the marked one listed so once its file is written; last
# a second link's name, which a link and Go to File find the file by, Go to File in one row
# though the window opened the link by its own path too.
drill_dangling() {
	mkdir "$vault/real"
	ln -s real/x.md "$vault/link.md"
	ln -s user@host.1:1 "$vault/.#note.md"
	echo "# Outside" >"$dir/outside.md"
	ln -s "$dir/outside.md" "$vault/.linked.md"
	echo "# Pre" >"$vault/real/pre.md"
	ln -s real/pre.md "$vault/pre.md"
	ln -s real/pre.md "$vault/shortcut.md"
	launch 60 ACCENT_BENCH_DANGLING=1 >"$dir/dangling"
	has "$dir/dangling" \
		'bench dangling open show_hidden=Some(true) link.md=b .#note.md=- .linked.md=fi pre.md=f+link real/pre.md=fi' \
		'bench dangling made gone.md=b .#other.md=-' \
		'bench dangling target link.md=f+link real/x.md=fi once=true' \
		'bench dangling alias followed=Some("real/pre.md")' \
		'bench dangling goto ["alias shortcut.md real/pre.md"]'
}

# A folder outside the vault shown as a shell's link shows one: listed under its heading, its own
# .gitignore dimming its build folder and a dot-named file dimmed, a file written in it listed
# within a second, one opened from its row as a tab on its own path, its text found by the Search
# pane under a heading of its own, a link to a folder inside it revealed there rather than listed
# twice, a folder of the vault revealed in the vault and the folder holding the vault refused, and
# the arrow keys walking from the vault's last row over the heading into the folder, a file's tab
# revealed in it, a note's link climbing out of the vault followed in the preview, and the
# folder taken out again by its ×, clicked through XTEST.
drill_outside() {
	out=$dir/out
	mkdir -p "$out/sub" "$out/build" "$vault/notes"
	echo 'build/' >"$out/.gitignore"
	printf '# A\nzorblatoutside\n' >"$out/a.md"
	echo 'built zorblatoutside' >"$out/build/b.md"
	echo 'deep' >"$out/sub/c.md"
	echo '# N' >"$vault/notes/n.md"
	launch 60 ACCENT_BENCH_OUTSIDE="$out" >"$dir/outside"
	has "$dir/outside" \
		'bench outside listed rows=["~:di", "~/build:d-dim", "~/sub:di", "~/.gitignore:fi-dim", "~/a.md:fi"]' \
		'bench outside down from=notes to=Some("~")' \
		'bench outside relisted fresh.md=true' \
		'bench outside opened key=Some("~/a.md")' \
		'bench outside search rows=Some(["Outside the Vault", "a.md"])' \
		'bench outside nested selected=Some("~/sub") roots=1' \
		'bench outside vault selected=Some("notes") roots=1' \
		'bench outside reveal selected=Some("~/a.md")' \
		'bench outside preview followed=true selected=Some("~/sub")' \
		'bench outside cell selected=Some("~/sub")' \
		'bench outside removed heading=false roots=0'
}

# The Graph tab opened on the whole vault, then unchecked round a note: the notes it links to and
# is linked from, a ghost for one not written yet, a press opening a note beside the graph as the
# other pane's preview with the keyboard left on the graph and growing the graph by its links,
# Info and Outline speaking for the note in front, the tab back with the session, its roots too,
# started again round a note it does not hold, settled in one frame with animations off, and
# opened on the whole vault again once closed.
drill_graph() {
	printf '# Alpha\n[[b]] [[c]] [[gone]] #topic ![[pic.png]]\n' >"$vault/a.md"
	echo '[[c]]' >"$vault/b.md"
	echo '[[f]]' >"$vault/c.md"
	echo 'alone' >"$vault/d.md"
	echo 'end' >"$vault/f.md"
	echo 'alone' >"$vault/lone.md"
	echo '[[a]]' >"$vault/e.md"
	echo 'import util' >"$vault/main.py"
	echo 'x = 1' >"$vault/util.py"
	cp "$repo/docs/guide/social-preview.png" "$vault/pic.png"
	launch 120 ACCENT_BENCH_GRAPH=check:a.md >"$dir/graph"
	launch 60 ACCENT_BENCH_GRAPH=restored >>"$dir/graph"
	expect graph
}

# GNOME Shell's search (`accent --search-provider`) asked as the shell asks it: the files the
# vault's index answers, its terms in any order, a host's address in the recent vaults answering
# nothing, their rows, and a row opened as `accent <vault> <file>` opens it. Each line is said
# with the call it answers.
drill_search_provider() {
	cli=$(dirname "$accent")/accent-cli
	test -x "$cli" || { echo "SKIPPED the search provider drill: no accent-cli"; return 0; }
	command -v gdbus >/dev/null || { echo "SKIPPED the search provider drill: no gdbus"; return 0; }
	mkdir -p "$vault/sub" "$XDG_CONFIG_HOME/accent"
	printf '# Alpha\nThe zebrafish swims.\n' >"$vault/a.md"
	printf '# Beta\nzebrafish again\n' >"$vault/sub/b.md"
	"$cli" index --vault "$vault" >/dev/null 2>&1
	printf 'recent_vaults = ["ssh://box/srv/x", "%s"]\n' "$vault" >"$XDG_CONFIG_HOME/accent/config.toml"
	name=io.github.stroblme.Accent.SearchProvider
	ask() {
		method=$1
		shift
		printf '%s ' "$method"
		gdbus call --session --dest $name --object-path /io/github/stroblme/Accent/SearchProvider \
			--method "org.gnome.Shell.SearchProvider2.$method" "$@" |
			sed "s|$vault|VAULT|g; s|'gicon': <'[^']*'>|'gicon': <icon>|g"
	}
	a="'[\"$vault\",\"a.md\"]'" b="'[\"$vault\",\"sub/b.md\"]'"
	"$accent" --search-provider &
	provider=$!
	gdbus wait --session --timeout 10 $name
	{
		ask GetInitialResultSet '["swims"]'
		ask GetInitialResultSet '["again"]'
		ask GetSubsearchResultSet "[$a, $b]" '["swims", "zebrafish"]'
		ask GetResultMetas "[$a, $b]"
		ask ActivateResult "$a" '["swims"]' 0
		gdbus wait --session --timeout 30 io.github.stroblme.Accent
	} >"$dir/provider"
	# What the provider started, its one child.
	app=$(cat /proc/$provider/task/*/children | tr -d ' \n')
	echo "Opened $(tr '\0' ' ' </proc/"$app"/cmdline | cut -d' ' -f2- | sed "s|$vault|VAULT|; s| $||")" \
		>>"$dir/provider"
	kill "$app" $provider
	has "$dir/provider" \
		"GetInitialResultSet (['[\"VAULT\",\"a.md\"]'],)" \
		"GetInitialResultSet (['[\"VAULT\",\"sub/b.md\"]'],)" \
		"GetSubsearchResultSet (['[\"VAULT\",\"a.md\"]'],)" \
		"GetResultMetas ([{'description': <'The zebrafish swims.'>, 'gicon': <icon>, 'id': <'[\"VAULT\",\"a.md\"]'>, 'name': <'Alpha'>}, {'description': <'zebrafish again'>, 'gicon': <icon>, 'id': <'[\"VAULT\",\"sub/b.md\"]'>, 'name': <'Beta'>}],)" \
		"ActivateResult ()" \
		"Opened VAULT a.md"
}

if [ -n "${HEADLESS_DIR-}" ]; then
	# Inside the launch headless.sh set up for the one drill named.
	dir=$HEADLESS_DIR vault=$HEADLESS_DIR/vault
	"drill_$1"
else
	# shellcheck disable=SC2046 # one word per drill name
	[ $# -gt 0 ] || set -- $(sed -n 's/^drill_\([a-z_]*\)() {$/\1/p' "$0")
	for drill; do
		echo "drill $drill"
		"$repo/build-aux/headless.sh" "$0" "$accent" "$pdfium" "$drill"
	done
fi

//! Running a Jupyter notebook (`Vault::kernel_*`): the tab's kernel, the runs it was sent and
//! what they leave in their cells, and the run commands. A run changes the model outside the
//! history, being the kernel's and not an edit, and the cells it changed are drawn once per turn
//! of the event pump; Clear Outputs is an edit. A notebook in another language than Python runs
//! on a kernelspec of its language, which the Code pane's dropdown picks (user decision
//! 2026-10-27).

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};

use accent_api::kernel::{self as kernels, Info, News, Spec, Specs, Start, Status};
#[cfg(feature = "bench")]
use accent_core::notebook::output::Output;
use accent_core::notebook::{CellId, Edit, Format, Kind, Run};
use serde_json::Value;

use super::NotebookTab;
use super::cell::{Execution, Turn};
use crate::sidebar::{KernelChoices, KernelState};
use crate::*;

/// Kernel session numbers, unique in the process and so in any vault.
static SESSIONS: AtomicU64 = AtomicU64::new(0);

struct RunJob {
    cell: CellId,
    source: String,
}

/// One output of a run's news: a display, a result or an error, with its display ID, or a
/// change to a stream's text (`News::Stream`).
enum Arrived {
    Data(Value, Option<String>),
    Stream {
        name: String,
        at: Option<usize>,
        replaced: usize,
        text: String,
    },
}

fn after_run(last: Execution, status: Status, still_queued: bool) -> (Execution, Execution) {
    let last = match status {
        Status::Ok => Execution::Succeeded,
        Status::Error => Execution::Failed,
        Status::Aborted => last,
    };
    let shown = if still_queued {
        Execution::Running
    } else {
        last
    };
    (last, shown)
}

fn queued_for(kernel: Option<&Kernel>, id: CellId) -> bool {
    kernel.is_some_and(|k| k.runs.borrow().values().any(|job| job.cell == id))
}

pub(super) fn queued_for_source(kernel: Option<&Kernel>, id: CellId, source: &str) -> bool {
    kernel.is_some_and(|k| {
        k.runs
            .borrow()
            .values()
            .any(|job| job.cell == id && job.source == source)
    })
}

/// Where cell `id` stands with `kernel`: the first run not done is the one it is on, once it has
/// started; the rest wait.
fn turn_of(kernel: Option<&Kernel>, id: CellId) -> Turn {
    let Some(kernel) = kernel else {
        return Turn::Free;
    };
    let runs = kernel.runs.borrow();
    let on = runs.values().next().map(|job| job.cell);
    if on == Some(id) && kernel.info.borrow().is_some() {
        Turn::Running
    } else if runs.values().any(|job| job.cell == id) {
        Turn::Waiting
    } else {
        Turn::Free
    }
}

fn output_save_due(kernel: Option<&Kernel>) -> bool {
    kernel.is_none_or(|kernel| kernel.runs.borrow().is_empty())
}

#[cfg(test)]
mod tests {
    use super::super::cell::Execution;
    use super::*;

    #[test]
    fn queued_and_aborted_runs_keep_the_last_settled_result() {
        assert_eq!(Execution::Unrun.stale(), Execution::Unrun);
        assert_eq!(Execution::Succeeded.stale(), Execution::StaleSucceeded);
        assert_eq!(Execution::Failed.stale(), Execution::StaleFailed);
        let (last, shown) = after_run(Execution::Unrun, Status::Ok, true);
        assert_eq!((last, shown), (Execution::Succeeded, Execution::Running));
        assert_eq!(
            after_run(last, Status::Aborted, false),
            (Execution::Succeeded, Execution::Succeeded)
        );
        assert_eq!(
            after_run(Execution::Succeeded, Status::Error, false),
            (Execution::Failed, Execution::Failed)
        );
        assert_eq!(
            after_run(Execution::Succeeded, Status::Aborted, true),
            (Execution::Succeeded, Execution::Running)
        );
        assert_eq!(
            after_run(Execution::StaleFailed, Status::Aborted, false),
            (Execution::StaleFailed, Execution::StaleFailed)
        );
        assert_eq!(
            after_run(Execution::StaleSucceeded, Status::Ok, false),
            (Execution::Succeeded, Execution::Succeeded)
        );
    }

    #[test]
    fn a_queued_run_of_old_source_does_not_mark_the_edited_source_running() {
        let notebook =
            accent_core::notebook::read("cell.ipynb", accent_core::notebook::EMPTY_IPYNB).unwrap();
        let id = notebook.cells()[0].id();
        let kernel = Kernel {
            session: 1,
            ..Kernel::default()
        };
        kernel.runs.borrow_mut().insert(
            1,
            RunJob {
                cell: id,
                source: "old".into(),
            },
        );
        assert!(!queued_for_source(Some(&kernel), id, "new"));
        kernel.runs.borrow_mut().insert(
            2,
            RunJob {
                cell: id,
                source: "new".into(),
            },
        );
        assert!(queued_for_source(Some(&kernel), id, "new"));
    }

    #[test]
    fn only_the_run_the_kernel_is_on_can_be_stopped_from_its_cell() {
        let notebook = accent_core::notebook::read("cells.ipynb", TWO_CELLS).unwrap();
        let (a, b) = (notebook.cells()[0].id(), notebook.cells()[1].id());
        let kernel = Kernel {
            session: 1,
            ..Kernel::default()
        };
        assert_eq!(turn_of(None, a), Turn::Free);
        assert_eq!(turn_of(Some(&kernel), a), Turn::Free);
        for (run, cell) in [(1, a), (2, b)] {
            let source = String::new();
            kernel
                .runs
                .borrow_mut()
                .insert(run, RunJob { cell, source });
        }
        // A kernel still starting runs nothing yet: every cell waits for it.
        assert_eq!(turn_of(Some(&kernel), a), Turn::Waiting);
        kernel.info.replace(Some(Info {
            interpreter: "python3".into(),
            implementation: "ipython".into(),
            version: "9".into(),
        }));
        assert_eq!(turn_of(Some(&kernel), a), Turn::Running);
        assert_eq!(turn_of(Some(&kernel), b), Turn::Waiting);
        kernel.runs.borrow_mut().remove(&1);
        assert_eq!(turn_of(Some(&kernel), a), Turn::Free);
        assert_eq!(turn_of(Some(&kernel), b), Turn::Running);
    }

    /// Two empty code cells.
    const TWO_CELLS: &str = r#"{"cells": [
        {"cell_type": "code", "id": "a", "metadata": {}, "source": [], "outputs": [],
         "execution_count": null},
        {"cell_type": "code", "id": "b", "metadata": {}, "source": [], "outputs": [],
         "execution_count": null}
    ], "metadata": {}, "nbformat": 4, "nbformat_minor": 5}"#;

    #[test]
    fn stream_updates_save_only_after_the_run_finishes() {
        let notebook =
            accent_core::notebook::read("cell.ipynb", accent_core::notebook::EMPTY_IPYNB).unwrap();
        let kernel = Kernel {
            session: 1,
            ..Kernel::default()
        };
        assert!(output_save_due(Some(&kernel)));
        kernel.runs.borrow_mut().insert(
            1,
            RunJob {
                cell: notebook.cells()[0].id(),
                source: String::new(),
            },
        );
        assert!(!output_save_due(Some(&kernel)));
        kernel.runs.borrow_mut().clear();
        assert!(output_save_due(Some(&kernel)));
    }
}

/// A tab's kernel, from its start until it ends.
#[derive(Default)]
pub(super) struct Kernel {
    /// The number the vault knows it by.
    session: u64,
    /// What it answered once started; `None` while it starts.
    info: RefCell<Option<Info>>,
    /// The runs not done yet, by number, and their cells.
    runs: RefCell<BTreeMap<u64, RunJob>>,
    /// Runs yet to be sent, with their code: held while it starts, then sent one at a time,
    /// each once the last has reached it, so it takes them in the order they were given.
    outbox: RefCell<VecDeque<(u64, String)>>,
    sending: Cell<bool>,
    /// Runs whose next output clears their cell first, as `clear_output(wait=True)` asks.
    clear_next: RefCell<HashSet<u64>>,
    /// Runs begun whose cell still shows the last run's outputs, dimmed, until their first
    /// output takes their place or they end with none, and the count each began as.
    stale: RefCell<HashMap<u64, Option<u32>>>,
    last_run: Cell<u64>,
    /// The code each cell last ran as: the file the kernel names the cell's calls by.
    sent: RefCell<HashMap<CellId, String>>,
    /// The run Debug Cell runs under the debugger, while it is out: the outbox holds the rest
    /// until it is done (user decision 2026-11-19).
    debugged: Cell<Option<u64>>,
    /// What waits for its start, told whether it started.
    ready: RefCell<Vec<Ready>>,
}

/// What waits for a kernel's start, told whether it started.
type Ready = Box<dyn FnOnce(bool)>;

/// Tells what waits for a kernel's start whether it started, as the start ends however it ends.
struct Started(Rc<Kernel>);

impl Drop for Started {
    fn drop(&mut self) {
        let started = self.0.info.borrow().is_some();
        for ready in self.0.ready.take() {
            ready(started);
        }
    }
}

impl Kernel {
    /// Cell `id`'s `code` as a run the kernel takes in turn: its number.
    fn queue(&self, id: CellId, code: &str) -> u64 {
        let run = self.last_run.get() + 1;
        self.last_run.set(run);
        let job = RunJob {
            cell: id,
            source: code.to_string(),
        };
        self.runs.borrow_mut().insert(run, job);
        self.sent.borrow_mut().insert(id, code.to_string());
        run
    }
}

/// A tab's kernel, if it has one, and what runs changed that is yet to be drawn.
#[derive(Default)]
pub(super) struct Hold {
    kernel: RefCell<Option<Rc<Kernel>>>,
    /// The cells runs changed, each from its first output changed.
    dirty: RefCell<Vec<(CellId, usize)>>,
    /// A redraw is due at the end of this turn.
    due: Cell<bool>,
    /// The kernelspecs on the vault's machine as last listed, for a notebook in another language
    /// than Python; `None` until they are, and `listing` while the dropdown's first listing is
    /// under way.
    specs: RefCell<Option<Specs>>,
    listing: Cell<bool>,
    /// The kernelspec the reader picked for the notebook, by name: the vault's session's.
    pick: RefCell<Option<String>>,
}

impl NotebookTab {
    pub(super) fn set_execution(&self, id: CellId, state: Execution) {
        if let Some(view) = self.view_of(Some(id)) {
            view.execution.set(state);
            if self.tools.cell.get() == Some(id) {
                self.tools.show_execution(state);
            }
        }
    }

    fn settle_execution(&self, id: CellId, status: Status) {
        let Some(view) = self.view_of(Some(id)) else {
            return;
        };
        let still_queued = self.current_source_queued(id);
        let (last, shown) = after_run(view.last_result.get(), status, still_queued);
        view.last_result.set(last);
        self.set_execution(id, shown);
    }

    fn leave_execution(&self, id: CellId) {
        let Some(view) = self.view_of(Some(id)) else {
            return;
        };
        let still_queued = self.current_source_queued(id);
        let (_, shown) = after_run(view.last_result.get(), Status::Aborted, still_queued);
        self.set_execution(id, shown);
    }

    fn current_source_queued(&self, id: CellId) -> bool {
        self.sync_model();
        let model = self.model.borrow();
        let Some(at) = model.position(id) else {
            return false;
        };
        queued_for_source(self.kernel().as_deref(), id, model.cells()[at].source())
    }

    fn stale_execution(&self) {
        for view in self
            .views
            .borrow()
            .iter()
            .filter(|view| view.kind == Kind::Code)
        {
            let state = view.last_result.get().stale();
            view.last_result.set(state);
            self.set_execution(view.id, state);
        }
    }

    /// The kernelspec the reader picked for this notebook, by name, as the session keeps it.
    pub(crate) fn kernel_pick(&self) -> Option<String> {
        self.kernel.pick.borrow().clone()
    }

    pub(crate) fn set_kernel_pick(&self, name: Option<String>) {
        self.kernel.pick.replace(name);
    }

    /// The kernelspec this notebook in another language than Python runs on, from the last
    /// listing: the reader's pick, else the one it names, else the first of its language.
    fn kernelspec(&self) -> Option<Spec> {
        let specs = self.kernel.specs.borrow();
        let model = self.model.borrow();
        let pick = self.kernel.pick.borrow();
        let found = &specs.as_ref()?.specs;
        kernels::pick(found, model.language(), pick.as_deref(), model.kernel()).cloned()
    }

    /// What the dropdown names for a notebook in another language than Python: its kernelspec,
    /// "No <language> kernel" once none is found, and the language until the listing answers.
    /// `None` for a Python notebook, whose dropdown names the vault's Python.
    fn kernel_face(&self) -> Option<String> {
        if self.is_python() {
            return None;
        }
        let language = self.model.borrow().language().to_string();
        let listed = self.kernel.specs.borrow().is_some();
        Some(match (self.kernelspec(), listed) {
            (Some(spec), _) => spec.display_name,
            (None, true) => format!("No {language} kernel"),
            (None, false) => language,
        })
    }

    /// The dropdown's list: the last listing's kernelspecs of the notebook's language.
    fn kernel_choices(&self) -> KernelChoices {
        let language = self.model.borrow().language().to_string();
        let listed = self.kernel.specs.borrow().clone();
        let Specs { specs, searched } = listed.unwrap_or(Specs {
            specs: Vec::new(),
            searched: Vec::new(),
        });
        KernelChoices {
            specs: kernels::of_language(&specs, &language).cloned().collect(),
            picked: self.kernelspec().map(|spec| spec.name),
            language,
            searched,
        }
    }

    /// Why Run refuses this notebook while no kernelspec of its language is found: the kernel it
    /// names, else its language.
    fn missing_kernel(&self) -> String {
        let model = self.model.borrow();
        match model.kernel() {
            Some(name) => {
                format!("The {name} kernel required by this notebook is not installed")
            }
            None => format!("No {} kernel is installed", model.language()),
        }
    }

    /// The number the vault knows the tab's kernel by, once it has answered.
    pub(crate) fn kernel_session(&self) -> Option<u64> {
        let kernel = self.kernel()?;
        kernel.info.borrow().is_some().then_some(kernel.session)
    }

    /// Whether the kernel runs cells or has some waiting for it.
    pub(crate) fn kernel_busy(&self) -> bool {
        self.kernel().is_some_and(|k| !k.runs.borrow().is_empty())
    }

    /// Whether Debug Cell's run `run` is still out.
    pub(crate) fn runs_debugged(&self, run: u64) -> bool {
        self.kernel()
            .is_some_and(|k| k.debugged.get() == Some(run) && k.runs.borrow().contains_key(&run))
    }

    /// The code each cell last ran as on the kernel.
    pub(crate) fn sent_code(&self) -> Vec<(CellId, String)> {
        let kernel = self.kernel();
        let sent = kernel.as_ref().map(|k| k.sent.borrow().clone());
        sent.unwrap_or_default().into_iter().collect()
    }

    /// Whether a kernel runs for the tab, which then stays in its window.
    pub(crate) fn kernel_runs(&self) -> bool {
        self.kernel.kernel.borrow().is_some()
    }

    pub(super) fn kernel(&self) -> Option<Rc<Kernel>> {
        self.kernel.kernel.borrow().clone()
    }

    /// The cells whose runs wait or run, which count `[*]`: what a preview tab's view shows.
    pub fn queued(&self) -> Vec<CellId> {
        let kernel = self.kernel();
        let runs = kernel
            .as_ref()
            .map(|k| k.runs.borrow().values().map(|j| j.cell).collect());
        runs.unwrap_or_default()
    }

    /// Cell `id`'s count as the model has it, or `[*]` while a run of it waits or runs; and the
    /// cell buttons' Run Cell or Stop, the run the kernel is on having changed with it.
    fn relabel(&self, id: CellId) {
        if let Some(told) = self.on_count.get() {
            told();
        }
        self.show_turn();
        let Some(view) = self.view_of(Some(id)) else {
            return;
        };
        let queued = queued_for(self.kernel().as_deref(), id);
        let model = self.model.borrow();
        match (queued, model.position(id)) {
            (true, _) => view.set_count("[*]"),
            (false, Some(at)) => view.set_count(&super::cell::count_label(&model.cells()[at])),
            (false, None) => {}
        }
    }

    /// Cell `id`'s outputs and count drawn afresh, after an edit that changed them.
    pub(super) fn redraw_cell(&self, id: CellId) {
        let outputs = {
            let model = self.model.borrow();
            model
                .position(id)
                .map(|at| model.cells()[at].outputs().to_vec())
        };
        if let (Some(view), Some(outputs)) = (self.view_of(Some(id)), outputs) {
            view.outputs.show(0, &outputs);
        }
        self.relabel(id);
    }

    /// Undo or Redo made `edits`: the views keep their outputs otherwise (`reconcile`).
    pub(super) fn redraw_outputs(&self, edits: &[Edit]) {
        for edit in edits {
            if let Edit::Outputs { id, .. } = edit {
                self.redraw_cell(*id);
            }
        }
    }

    /// Clear Outputs, the selected cell's, or Clear All Outputs: one edit, which Undo walks back.
    pub(crate) fn clear_outputs(self: &Rc<Self>, all: bool) {
        self.sync_model();
        let ids: Vec<CellId> = {
            let model = self.model.borrow();
            let cleared = |c: &&accent_core::notebook::Cell| {
                (all || self.selected.get() == Some(c.id()))
                    && c.kind() == Kind::Code
                    && (c.count().is_some() || !c.outputs().is_empty())
            };
            model
                .cells()
                .iter()
                .filter(cleared)
                .map(|c| c.id())
                .collect()
        };
        let edits = ids.iter().map(|&id| Edit::Outputs {
            id,
            run: Some(Run::new(None, Vec::new())),
        });
        let edits: Vec<Edit> = edits.collect();
        if self.operate(|nb| Some(nb.apply_all(edits))) {
            for id in ids {
                self.redraw_cell(id);
            }
        }
    }

    /// Select the cell after `id` with the keyboard in it, adding a code cell past the last.
    fn advance(self: &Rc<Self>, id: CellId) {
        let next = {
            let model = self.model.borrow();
            let at = model.position(id);
            at.and_then(|at| model.cells().get(at + 1)).map(|c| c.id())
        };
        match next {
            Some(next) => self.focus_cell(next),
            None => self.insert(Kind::Code, true),
        }
    }

    /// Cell `id`'s outputs go and it counts `count`: as a run begins, and as it clears them.
    /// What it shows next is new, and fades in.
    fn empty_run(self: &Rc<Self>, id: CellId, count: Option<u32>) {
        let run = Some(Run::new(count, Vec::new()));
        if self
            .model
            .borrow_mut()
            .apply(Edit::Outputs { id, run })
            .is_some()
        {
            if let Some(view) = self.view_of(Some(id)) {
                view.outputs.mark_cleared();
            }
            self.ran(id, 0);
        }
    }

    fn count_of(&self, id: CellId) -> Option<u32> {
        let model = self.model.borrow();
        model.position(id).and_then(|at| model.cells()[at].count())
    }

    /// One more output of cell `id`'s run, or its last stream as the kernel's news has it now.
    fn add_output(self: &Rc<Self>, id: CellId, output: Arrived) {
        let shown = {
            let mut model = self.model.borrow_mut();
            let added = match output {
                Arrived::Data(output, display_id) => model.push_output(id, output, display_id),
                Arrived::Stream {
                    name,
                    at,
                    replaced,
                    text,
                } => model.stream(id, &name, at, replaced, &text),
            };
            added.and_then(|_| {
                let at = model.position(id)?;
                Some(model.cells()[at].outputs().len())
            })
        };
        if let Some(shown) = shown {
            self.ran(id, shown.saturating_sub(1));
        }
    }

    /// The run of cell `id` is done, counted `count`.
    fn finish_run(self: &Rc<Self>, id: CellId, count: Option<u32>) {
        if self.model.borrow_mut().set_count(id, count).is_some() {
            self.changed_soon();
            self.save_soon();
        }
    }

    /// Cell `id`'s outputs from the `from`th on changed: drawn at the end of this turn.
    fn ran(self: &Rc<Self>, id: CellId, from: usize) {
        {
            let mut dirty = self.kernel.dirty.borrow_mut();
            match dirty.iter_mut().find(|(cell, _)| *cell == id) {
                Some((_, first)) => *first = (*first).min(from),
                None => dirty.push((id, from)),
            }
        }
        self.changed_soon();
    }

    /// Draw what runs changed and mark the notebook changed, once per turn of the event pump, as
    /// a turn may carry many outputs. At the default priority, not an idle's: a text view lays
    /// out its lines above that, and while a stream's grew no cell was drawn (2026-11-06).
    fn changed_soon(self: &Rc<Self>) {
        if self.kernel.due.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::idle_add_local_full(glib::Priority::DEFAULT, move || {
            let Some(tab) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            tab.kernel.due.set(false);
            for (id, from) in tab.kernel.dirty.take() {
                if let Some(view) = tab.view_of(Some(id)) {
                    let model = tab.model.borrow();
                    if let Some(at) = model.position(id) {
                        let outputs = model.cells()[at].outputs();
                        view.outputs
                            .show(from, outputs.get(from..).unwrap_or_default());
                    }
                    // Dimmed until what took the last run's place is drawn, in the same frame.
                    view.outputs.set_stale(tab.shows_stale(id));
                }
            }
            tab.mark_changed();
            if output_save_due(tab.kernel().as_deref()) {
                tab.save_soon();
            }
            glib::ControlFlow::Break
        });
    }

    /// Whether cell `id` still shows the outputs of the run before the one it is in.
    fn shows_stale(&self, id: CellId) -> bool {
        self.kernel().is_some_and(|kernel| {
            let runs = kernel.runs.borrow();
            let stale = kernel.stale.borrow();
            stale
                .keys()
                .any(|run| runs.get(run).is_some_and(|job| job.cell == id))
        })
    }

    fn end_ask(&self, id: CellId) {
        if let Some(view) = self.view_of(Some(id)) {
            view.end_ask();
        }
    }

    /// Cell `id` says the kernel stopped sending output, offering Restart Kernel there, which
    /// selects the cell first, as its buttons do, so that the notebook is the one restarted.
    fn say_muted(self: &Rc<Self>, id: CellId) {
        let Some(view) = self.view_of(Some(id)) else {
            return;
        };
        let weak = Rc::downgrade(self);
        view.say_muted(move || {
            if let Some(tab) = weak.upgrade() {
                tab.select(id);
                if let Some((_, editor)) = tab.editor(id) {
                    editor.view.grab_focus();
                }
                let _ = tab.scroller.activate_action("win.notebook-restart", None);
            }
        });
    }

    /// The kernel sends output again, or is over: no cell says it stopped.
    fn unmute(&self) {
        self.views.borrow().iter().for_each(|view| view.end_muted());
    }

    /// The kernel is over: its runs end where they are, each cell counted as the model has it,
    /// one still showing the last run's outputs has none, and none says it stopped sending output.
    fn kernel_over(self: &Rc<Self>) {
        let Some(kernel) = self.kernel.kernel.take() else {
            return;
        };
        self.unmute();
        self.stale_execution();
        kernel.outbox.take();
        let stale = kernel.stale.take();
        for (run, RunJob { cell: id, .. }) in kernel.runs.take() {
            if let Some(&count) = stale.get(&run) {
                self.empty_run(id, count);
            }
            self.end_ask(id);
            self.relabel(id);
        }
    }

    /// Where cell `id` stands with the kernel.
    pub(super) fn turn(&self, id: CellId) -> Turn {
        turn_of(self.kernel().as_deref(), id)
    }

    /// The cell buttons' Run Cell, or Stop, as the cell they serve stands with the kernel.
    fn show_turn(&self) {
        if let Some(id) = self.tools.cell.get() {
            self.tools.show_turn(self.turn(id));
        }
    }

    /// The kernel as the Code pane's strip shows it.
    fn kernel_state(&self) -> KernelState {
        let Some(kernel) = self.kernel() else {
            return KernelState::Off;
        };
        let info = kernel.info.borrow();
        let Some(info) = info.as_ref() else {
            return KernelState::Starting;
        };
        let what = format!(
            "{} {} in {}",
            info.implementation, info.version, info.interpreter
        );
        let busy = !kernel.runs.borrow().is_empty();
        KernelState::Up { what, busy }
    }

    /// Bring `widget`, just added, into view once it is laid out, a margin inside, as a caret is
    /// kept: the viewport scrolls to nothing on its own (`open`).
    fn bring_into_view(self: &Rc<Self>, widget: &gtk::Widget) {
        let weak = Rc::downgrade(self);
        widget.add_tick_callback(move |widget, _| {
            let Some(tab) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            // Not laid out yet: the frame it was added in lays it out after its ticks.
            if widget.height() == 0 && widget.is_mapped() {
                return glib::ControlFlow::Continue;
            }
            let bounds = tab.content().and_then(|c| widget.compute_bounds(&c));
            if let Some(bounds) = bounds {
                let adjustment = tab.scroller.vadjustment();
                let (top, bottom) = (
                    f64::from(bounds.y()),
                    f64::from(bounds.y() + bounds.height()),
                );
                let margin = 24.0;
                if top < adjustment.value() {
                    adjustment.set_value(top - margin);
                } else if bottom > adjustment.value() + adjustment.page_size() {
                    adjustment.set_value(bottom - adjustment.page_size() + margin);
                }
            }
            glib::ControlFlow::Break
        });
    }
}

impl App {
    /// Why `tab` runs nothing where it is, `None` when it can run: a Jupyter notebook in a vault.
    pub(crate) fn why_not_run(&self, tab: &NotebookTab) -> Option<&'static str> {
        if self.vault().is_none() || doc::is_loose_key(&tab.key()) {
            return Some("it is not in a vault");
        }
        if tab.model.borrow().format() != Format::Ipynb {
            return Some("marimo runs its own notebooks");
        }
        None
    }

    /// `tab`'s cells may run now, else a toast says why not.
    fn may_run(&self, tab: &NotebookTab) -> bool {
        let why = match tab.presenting.get() {
            true => Some("it is being presented"),
            false => self.why_not_run(tab),
        };
        if let Some(why) = why {
            self.kernel_toast(&format!("Cannot run the notebook: {why}"));
        }
        why.is_none()
    }

    /// Run Cell, or Run Cell and Advance (`advance`): the selected cell's code run, then the
    /// next cell selected, a code cell added past the last; a markdown cell only advances.
    pub(crate) fn run_selected(self: &Rc<Self>, tab: &Rc<NotebookTab>, advance: bool) {
        let Some(id) = tab.selected.get() else {
            return;
        };
        if !self.may_run(tab) {
            return;
        }
        self.run_cells(tab, &[id]);
        if advance {
            tab.advance(id);
        }
    }

    /// Run All: every code cell in order, an error stopping the rest.
    pub(crate) fn run_all(self: &Rc<Self>, tab: &Rc<NotebookTab>) {
        if !self.may_run(tab) {
            return;
        }
        let ids: Vec<CellId> = tab.model.borrow().cells().iter().map(|c| c.id()).collect();
        self.run_cells(tab, &ids);
    }

    /// Send the code cells among `ids` to the tab's kernel, started first if need be; the kernel
    /// takes them in turn. A cell with no code is not run, as in JupyterLab.
    fn run_cells(self: &Rc<Self>, tab: &Rc<NotebookTab>, ids: &[CellId]) {
        let Some(vault) = self.vault().cloned() else {
            return;
        };
        tab.sync_model();
        let codes: Vec<(CellId, String)> = {
            let model = tab.model.borrow();
            let cells = ids
                .iter()
                .filter_map(|&id| Some(&model.cells()[model.position(id)?]));
            cells
                .filter(|c| c.kind() == Kind::Code && !c.source().trim().is_empty())
                .map(|c| (c.id(), c.source().to_string()))
                .collect()
        };
        if codes.is_empty() {
            return;
        }
        let kernel = tab
            .kernel()
            .unwrap_or_else(|| self.start_kernel(tab, &vault));
        for (id, code) in codes {
            let run = kernel.queue(id, &code);
            kernel.outbox.borrow_mut().push_back((run, code));
            tab.set_execution(id, Execution::Running);
            tab.relabel(id);
        }
        self.send_runs(tab, &kernel);
        self.sync_kernel();
    }

    /// `tab`'s kernel, started if need be, once it has answered, `ready` told whether it did.
    pub(crate) fn kernel_ready(
        self: &Rc<Self>,
        tab: &Rc<NotebookTab>,
        ready: impl FnOnce(bool) + 'static,
    ) {
        let Some(vault) = self.vault().cloned() else {
            return ready(false);
        };
        let kernel = tab
            .kernel()
            .unwrap_or_else(|| self.start_kernel(tab, &vault));
        let started = kernel.info.borrow().is_some();
        match started {
            true => ready(true),
            false => kernel.ready.borrow_mut().push(Box::new(ready)),
        }
        self.sync_kernel();
    }

    /// Run cell `id`'s `code` as Debug Cell does, once the debugger is attached: its run held out
    /// of the outbox until then, and the rest held behind it until it is done. The run's number.
    pub(crate) fn hold_run(
        self: &Rc<Self>,
        tab: &Rc<NotebookTab>,
        id: CellId,
        code: &str,
    ) -> Option<u64> {
        let vault = self.vault().cloned()?;
        let kernel = tab
            .kernel()
            .unwrap_or_else(|| self.start_kernel(tab, &vault));
        let run = kernel.queue(id, code);
        kernel.debugged.set(Some(run));
        tab.set_execution(id, Execution::Running);
        tab.relabel(id);
        self.sync_kernel();
        Some(run)
    }

    /// Debug Cell's run `run` is not run after all: its cell is as it was, and the runs held
    /// behind it go.
    pub(crate) fn drop_run(self: &Rc<Self>, tab: &Rc<NotebookTab>, run: u64) {
        let Some(kernel) = tab.kernel() else {
            return;
        };
        if kernel.debugged.get() == Some(run) {
            kernel.debugged.set(None);
        }
        if let Some(RunJob { cell: id, .. }) = kernel.runs.borrow_mut().remove(&run) {
            tab.leave_execution(id);
            tab.relabel(id);
        }
        self.send_runs(tab, &kernel);
        self.sync_kernel();
    }

    /// Send Debug Cell's run `run`, held until now; one that cannot be sent is dropped.
    pub(crate) fn send_held(self: &Rc<Self>, tab: &Rc<NotebookTab>, run: u64) {
        let (Some(vault), Some(kernel)) = (self.vault().cloned(), tab.kernel()) else {
            return;
        };
        let code = kernel.runs.borrow().get(&run).map(|job| job.source.clone());
        let Some(code) = code else {
            return;
        };
        let sent = vault.kernel_execute(kernel.session, run, code);
        let (app, weak) = (Rc::downgrade(self), Rc::downgrade(tab));
        glib::spawn_future_local(async move {
            if let Err(e) = sent.await
                && let (Some(app), Some(tab)) = (app.upgrade(), weak.upgrade())
            {
                app.kernel_toast(&format!("Cannot run the cell: {e}"));
                app.drop_run(&tab, run);
            }
        });
    }

    /// Start a kernel for `tab`; the runs it is given meanwhile wait for its answer.
    fn start_kernel(self: &Rc<Self>, tab: &Rc<NotebookTab>, vault: &Arc<Vault>) -> Rc<Kernel> {
        tab.stale_execution();
        let kernel = Rc::new(Kernel {
            session: SESSIONS.fetch_add(1, Ordering::Relaxed) + 1,
            ..Kernel::default()
        });
        tab.kernel.kernel.replace(Some(kernel.clone()));
        let (notebook, python) = (tab.key(), tab.is_python());
        let (app, weak) = (Rc::downgrade(self), Rc::downgrade(tab));
        let (vault, starting) = (vault.clone(), kernel.clone());
        glib::spawn_future_local(async move {
            let _started = Started(starting.clone());
            let kernel = starting;
            let ours =
                |tab: &Rc<NotebookTab>| tab.kernel().is_some_and(|k| Rc::ptr_eq(&k, &kernel));
            // Another language's kernelspecs are looked for afresh, and the notebook is not run
            // while none of its language is found (user decision 2026-10-27).
            let spec = match python {
                true => None,
                false => {
                    let listed = vault.kernel_specs().await;
                    let (Some(app), Some(tab)) = (app.upgrade(), weak.upgrade().filter(ours))
                    else {
                        return;
                    };
                    let refused = match listed {
                        Ok(specs) => {
                            tab.kernel.specs.replace(Some(specs));
                            tab.kernelspec().is_none().then(|| tab.missing_kernel())
                        }
                        Err(e) => Some(format!("Cannot list the kernels: {e}")),
                    };
                    if let Some(why) = refused {
                        app.kernel_toast(&why);
                        tab.kernel_over();
                        app.sync_kernel();
                        return;
                    }
                    tab.kernelspec().map(|spec| spec.name)
                }
            };
            let start = Start {
                notebook,
                kernel: spec,
            };
            let started = vault.kernel_start(kernel.session, &start).await;
            let Some(app) = app.upgrade() else { return };
            let tab = weak.upgrade().filter(ours);
            match (started, tab) {
                (Ok(info), Some(tab)) => {
                    kernel.info.replace(Some(info));
                    // Its first run is the one it is on now.
                    tab.show_turn();
                    app.send_runs(&tab, &kernel);
                    app.sync_kernel();
                }
                // Shut down, restarted or closed while it started.
                (Ok(_), None) => app.send_kernel_stop(kernel.session),
                (Err(e), Some(tab)) => {
                    app.kernel_toast(&format!("Cannot start the kernel: {e}"));
                    tab.kernel_over();
                    app.sync_kernel();
                }
                (Err(_), None) => {}
            }
        });
        kernel
    }

    /// Send the kernel's outbox, one run at a time, once it has started: overlapping sends may
    /// reach it in either order. A run that cannot be sent is over unrun.
    fn send_runs(self: &Rc<Self>, tab: &Rc<NotebookTab>, kernel: &Rc<Kernel>) {
        let Some(vault) = self.vault().cloned() else {
            return;
        };
        let held = kernel.debugged.get().is_some();
        if kernel.info.borrow().is_none() || held || kernel.sending.replace(true) {
            return;
        }
        let (app, tab, kernel) = (Rc::downgrade(self), Rc::downgrade(tab), kernel.clone());
        glib::spawn_future_local(async move {
            loop {
                let next = kernel.outbox.borrow_mut().pop_front();
                let Some((run, code)) = next else { break };
                let Err(e) = vault.kernel_execute(kernel.session, run, code).await else {
                    continue;
                };
                let (Some(app), Some(tab)) = (app.upgrade(), tab.upgrade()) else {
                    break;
                };
                // A kernel that ended meanwhile has said so already.
                if !tab.kernel().is_some_and(|k| Rc::ptr_eq(&k, &kernel)) {
                    break;
                }
                let unsent = kernel.runs.borrow_mut().remove(&run);
                if let Some(RunJob { cell: id, .. }) = unsent {
                    tab.leave_execution(id);
                    tab.relabel(id);
                }
                app.kernel_toast(&format!("Cannot run the cell: {e}"));
                app.sync_kernel();
            }
            kernel.sending.set(false);
        });
    }

    /// Interrupt Kernel: SIGINT to what it runs, or an `interrupt_request` for a kernelspec that
    /// asks for one, as Jupyter sends them. While Debug Cell's run is out it is Stop Debugging,
    /// which lets the debugger go first: debugpy paused at a breakpoint takes a SIGINT and the
    /// kernel then answers nothing more.
    pub(crate) fn interrupt_kernel(self: &Rc<Self>, tab: &NotebookTab) {
        let (Some(vault), Some(kernel)) = (self.vault(), tab.kernel()) else {
            return;
        };
        if kernel.debugged.get().is_some() && self.debugger.running() {
            return self.stop_debugging();
        }
        let sent = vault.kernel_interrupt(kernel.session);
        glib::spawn_future_local(async move {
            if let Err(e) = sent.await {
                tracing::warn!("cannot interrupt the kernel: {e}");
            }
        });
    }

    /// Restart Kernel: this one ended and another started, the cells keeping what they hold.
    pub(crate) fn restart_kernel(self: &Rc<Self>, tab: &Rc<NotebookTab>) {
        let Some(vault) = self.vault().cloned().filter(|_| tab.kernel_runs()) else {
            return;
        };
        self.stop_kernel(tab);
        self.start_kernel(tab, &vault);
        self.sync_kernel();
    }

    /// Shut Down Kernel; the next run starts another.
    pub(crate) fn shut_down_kernel(&self, tab: &Rc<NotebookTab>) {
        self.stop_kernel(tab);
        self.sync_kernel();
    }

    /// End `tab`'s kernel, if it has one: Shut Down, Restart and the tab closing.
    pub(crate) fn stop_kernel(&self, tab: &Rc<NotebookTab>) {
        if let Some(kernel) = tab.kernel() {
            tab.kernel_over();
            tab.save_soon();
            self.send_kernel_stop(kernel.session);
        }
    }

    fn send_kernel_stop(&self, session: u64) {
        let Some(vault) = self.vault() else {
            return;
        };
        let stopped = vault.kernel_stop(session);
        glib::spawn_future_local(async move {
            if let Err(e) = stopped.await {
                tracing::warn!("stopping the kernel: {e}");
            }
        });
    }

    /// The vault's link dropped, and every kernel on its host with it: nothing is left to tell.
    pub(crate) fn kernels_lost(&self) {
        for tab in self.notebooks() {
            tab.kernel_over();
            tab.save_soon();
        }
        self.sync_kernel();
    }

    /// What a kernel says on its own; an ended kernel's news is dropped.
    pub(crate) fn on_kernel(self: &Rc<Self>, session: u64, news: News) {
        let found = self.notebooks().into_iter().find_map(|tab| {
            let kernel = tab.kernel().filter(|k| k.session == session)?;
            Some((tab, kernel))
        });
        let Some((tab, kernel)) = found else {
            return;
        };
        let cell = |run: u64| kernel.runs.borrow().get(&run).map(|job| job.cell);
        // The run's first output takes the place of the last run's, or of what it cleared.
        let first_output = |run: u64, output: Arrived| {
            if let Some(id) = cell(run) {
                let stale = kernel.stale.borrow_mut().remove(&run);
                let wait = kernel.clear_next.borrow_mut().remove(&run);
                match (stale, wait) {
                    (Some(count), _) => tab.empty_run(id, count),
                    (None, true) => tab.empty_run(id, tab.count_of(id)),
                    (None, false) => {}
                }
                tab.add_output(id, output);
            }
        };
        match news {
            // The last run's outputs stay, dimmed, for the new ones to be held against. Its IOPub
            // said so, so a run that ended muted had not seen it stop for good.
            News::Started { run, count } => {
                tab.unmute();
                if let Some(id) = cell(run) {
                    kernel.stale.borrow_mut().insert(run, count);
                    if let Some(view) = tab.view_of(Some(id)) {
                        view.outputs.set_stale(true);
                    }
                }
            }
            News::Output {
                run,
                output,
                display_id,
            } => first_output(run, Arrived::Data(output, display_id)),
            News::Stream {
                run,
                name,
                at,
                replaced,
                text,
            } => first_output(
                run,
                Arrived::Stream {
                    name,
                    at,
                    replaced,
                    text,
                },
            ),
            News::Update { display_id, output } => {
                let changed = tab.model.borrow_mut().update_display(&display_id, output);
                for (id, from) in changed {
                    tab.ran(id, from);
                }
            }
            News::Clear { run, wait: true } => {
                kernel.clear_next.borrow_mut().insert(run);
            }
            News::Clear { run, wait: false } => {
                if let Some(id) = cell(run) {
                    let stale = kernel.stale.borrow_mut().remove(&run);
                    tab.empty_run(id, stale.unwrap_or_else(|| tab.count_of(id)));
                }
            }
            News::Input {
                run,
                prompt,
                password,
            } => {
                if let Some(id) = cell(run) {
                    self.ask(&tab, &kernel, id, &prompt, password);
                }
            }
            News::Done {
                run,
                status,
                count,
                muted,
            } => {
                kernel.clear_next.borrow_mut().remove(&run);
                let stale = kernel.stale.borrow_mut().remove(&run);
                let Some(RunJob { cell: id, source }) = kernel.runs.borrow_mut().remove(&run)
                else {
                    return;
                };
                // Over with no output: nothing takes the last run's place.
                if let Some(started) = stale {
                    tab.empty_run(id, started);
                }
                // An aborted run never started, and keeps what its cell had.
                if status != Status::Aborted {
                    tab.finish_run(id, count);
                }
                tab.sync_model();
                let same_source = {
                    let model = tab.model.borrow();
                    model
                        .position(id)
                        .is_some_and(|at| model.cells()[at].source() == source)
                };
                if same_source {
                    tab.settle_execution(id, status);
                } else {
                    tab.leave_execution(id);
                }
                tab.end_ask(id);
                if muted {
                    tab.say_muted(id);
                }
                tab.relabel(id);
                if kernel.debugged.get() == Some(run) {
                    kernel.debugged.set(None);
                    self.debugged_run_done(&tab, run);
                    self.send_runs(&tab, &kernel);
                }
                self.sync_kernel();
            }
            News::Ended { error } => {
                tab.kernel_over();
                tab.save_soon();
                if let Some(why) = error {
                    self.kernel_toast(&format!("The kernel ended: {why}"));
                }
                self.sync_kernel();
            }
        }
    }

    /// `input()` asks under cell `id`, the keyboard going to it in the notebook in front.
    fn ask(
        self: &Rc<Self>,
        tab: &Rc<NotebookTab>,
        kernel: &Kernel,
        id: CellId,
        prompt: &str,
        password: bool,
    ) {
        let (Some(view), Some(vault)) = (tab.view_of(Some(id)), self.vault().cloned()) else {
            return;
        };
        let (app, session) = (Rc::downgrade(self), kernel.session);
        let entry = view.ask(prompt, password, move |value| {
            let answered = vault.kernel_input(session, value);
            let app = app.clone();
            glib::spawn_future_local(async move {
                if let Err(e) = answered.await
                    && let Some(app) = app.upgrade()
                {
                    app.kernel_toast(&format!("Cannot send input to the kernel: {e}"));
                }
            });
        });
        if self.active_notebook().is_some_and(|n| Rc::ptr_eq(&n, tab)) {
            entry.grab_focus();
            tab.bring_into_view(&entry);
        }
    }

    /// The kernel commands as the Code pane's notebook's kernel allows them, and the pane's
    /// strip showing what it does, unless a debug session holds the pane or a notebook's
    /// preview tab is in front, which runs nothing.
    pub(crate) fn sync_kernel(&self) {
        let tab = self.code_doc().and_then(|doc| doc.notebook().cloned());
        let kernel = tab.as_ref().and_then(|tab| tab.kernel());
        let started = kernel.as_ref().is_some_and(|k| k.info.borrow().is_some());
        let busy = started && kernel.as_ref().is_some_and(|k| !k.runs.borrow().is_empty());
        let reads = self.previews_notebook();
        for (action, on) in [
            ("notebook-interrupt", busy && !reads),
            ("notebook-restart", started && !reads),
            ("notebook-shut-down", kernel.is_some() && !reads),
        ] {
            if let Some(action) = self
                .window
                .lookup_action(action)
                .and_downcast::<gio::SimpleAction>()
            {
                action.set_enabled(on);
            }
        }
        if let Some(sidebar) = self.sidebar.get() {
            let face = tab.as_ref().and_then(|tab| tab.kernel_face());
            sidebar.set_kernel_face(face.as_deref());
            let shown = tab
                .filter(|_| !self.debugger.running() && !reads)
                .map(|tab| tab.kernel_state());
            sidebar.set_kernel(shown.as_ref());
        }
    }

    /// The Code pane's notebook, if one in another language than Python: its kernelspecs
    /// listed once, so the dropdown can name its kernel.
    pub(crate) fn name_kernel(self: &Rc<Self>) {
        let Some(tab) = self.code_doc().and_then(|doc| doc.notebook().cloned()) else {
            return;
        };
        let hold = &tab.kernel;
        if tab.is_python() || hold.specs.borrow().is_some() || hold.listing.replace(true) {
            return;
        }
        let weak = Rc::downgrade(&tab);
        self.list_kernels(&tab, move |_| {
            if let Some(tab) = weak.upgrade() {
                tab.kernel.listing.set(false);
            }
        });
    }

    /// The dropdown's kernelspecs for the Code pane's notebook, listed afresh.
    pub(crate) fn kernel_choices(
        self: &Rc<Self>,
        then: Box<dyn FnOnce(Result<KernelChoices, String>)>,
    ) {
        let Some(tab) = self.code_doc().and_then(|doc| doc.notebook().cloned()) else {
            return;
        };
        let weak = Rc::downgrade(&tab);
        self.list_kernels(&tab, move |listed| {
            if let Some(tab) = weak.upgrade() {
                then(listed.map(|()| tab.kernel_choices()));
            }
        });
    }

    /// Keep `name` as the Code pane's notebook's kernelspec, in the vault's session: a kernel
    /// running keeps its own until restarted.
    pub(crate) fn pick_kernel(self: &Rc<Self>, name: String) {
        if let Some(tab) = self.code_doc().and_then(|doc| doc.notebook().cloned()) {
            tab.set_kernel_pick(Some(name));
            self.save_session_soon();
            self.sync_kernel();
        }
    }

    /// The kernelspecs on the vault's machine, kept for `tab`, the dropdown naming its kernel
    /// from them; `then` once listed, or with why not.
    fn list_kernels(
        self: &Rc<Self>,
        tab: &Rc<NotebookTab>,
        then: impl FnOnce(Result<(), String>) + 'static,
    ) {
        let Some(vault) = self.vault() else {
            return then(Err("the window has no vault".to_string()));
        };
        let listed = vault.kernel_specs();
        let (app, weak) = (Rc::downgrade(self), Rc::downgrade(tab));
        glib::spawn_future_local(async move {
            let listed = listed.await.map_err(|e| e.to_string());
            if let (Some(app), Some(tab), Ok(specs)) = (app.upgrade(), weak.upgrade(), &listed) {
                tab.kernel.specs.replace(Some(specs.clone()));
                app.sync_kernel();
            }
            then(listed.map(drop));
        });
    }

    fn kernel_toast(&self, text: &str) {
        self.add_toast(Toast::new(text).key("kernel"));
    }
}

/// What `ACCENT_BENCH_KERNEL` reads.
#[cfg(feature = "bench")]
impl NotebookTab {
    /// What the kernel answered as, as Restart Kernel's tooltip names it.
    pub fn bench_kernel_what(&self) -> String {
        match self.kernel_state() {
            KernelState::Up { what, .. } => what,
            KernelState::Starting => "starting".to_string(),
            KernelState::Off => "off".to_string(),
        }
    }

    pub fn bench_execution(&self, n: usize) -> Option<String> {
        let view = self.views.borrow().get(n).cloned()?;
        Some(format!("{:?}", view.execution.get()))
    }

    /// What cell `n`'s run button offers with the cell buttons in its rail, as under the pointer:
    /// `run`, `run-greyed` or `stop`. The buttons go back where they were.
    pub fn bench_turn(&self, n: usize) -> &'static str {
        let Some(view) = self.views.borrow().get(n).cloned() else {
            return "missing";
        };
        self.tools.place(Some(&view), self.turn(view.id));
        let (run, stop) = (&self.tools.run, &self.tools.stop);
        let offered = match (stop.get_visible(), run.get_visible(), run.is_sensitive()) {
            (true, ..) => "stop",
            (false, true, true) => "run",
            (false, true, false) => "run-greyed",
            (false, false, _) => "none",
        };
        self.place();
        offered
    }

    /// Cell `n`'s count label, its outputs as the model holds them, and how many its view shows.
    pub fn bench_cell(&self, n: usize) -> Option<(String, Vec<Output>, usize)> {
        let view = self.views.borrow().get(n).cloned()?;
        let model = self.model.borrow();
        let at = model.position(view.id)?;
        let outputs = model.cells()[at].outputs().to_vec();
        Some((view.count_text(), outputs, view.outputs.shown()))
    }

    /// How many of cell `n`'s outputs have faded in, and the opacity of each it shows.
    pub fn bench_faded(&self, n: usize) -> (usize, Vec<f64>) {
        let Some(view) = self.views.borrow().get(n).cloned() else {
            return (0, Vec::new());
        };
        let shown = (0..view.outputs.shown()).filter_map(|i| view.outputs.widget_of(i));
        (view.outputs.faded(), shown.map(|w| w.opacity()).collect())
    }

    /// The widget output `i` of cell `n` is drawn in, scrolled into view.
    pub fn bench_output_widget(&self, n: usize, i: usize) -> Option<gtk::Widget> {
        let widget = self.views.borrow().get(n)?.outputs.widget_of(i)?;
        let bounds = widget.compute_bounds(&self.scroller)?;
        let adjustment = self.scroller.vadjustment();
        let page = adjustment.page_size() as f32;
        if bounds.y() < 0.0 || bounds.y() + bounds.height() > page {
            adjustment.set_value(adjustment.value() + f64::from(bounds.y()) - 40.0);
        }
        Some(widget)
    }

    /// Whether cell `n`'s outputs are dimmed as the last run's.
    pub fn bench_stale(&self, n: usize) -> bool {
        self.views
            .borrow()
            .get(n)
            .is_some_and(|v| v.outputs.is_stale())
    }

    /// Whether a run waits or runs, or what one changed is still to be drawn: the drawing waits
    /// for an idle, which a busy loop runs after the drill's own timeouts.
    pub fn bench_busy(&self) -> bool {
        self.kernel().is_some_and(|k| !k.runs.borrow().is_empty()) || self.kernel.due.get()
    }

    /// What cell `n` says under its outputs once the kernel stopped sending output.
    pub fn bench_muted(&self, n: usize) -> Option<gtk::Label> {
        self.views.borrow().get(n)?.muted()
    }

    /// The prompt `input()` shows, whether its entry hides what is typed, and the entry.
    pub fn bench_asking(&self) -> Option<(String, bool, gtk::Widget)> {
        self.views.borrow().iter().find_map(|v| v.asking())
    }

    /// How many of the cells' text views are allocated a height other than the one they ask for.
    pub fn bench_unfit(&self) -> usize {
        self.views
            .borrow()
            .iter()
            .flat_map(|v| v.text_views())
            .filter(|v| {
                v.width() > 0 && v.measure(gtk::Orientation::Vertical, v.width()).1 != v.height()
            })
            .count()
    }
}

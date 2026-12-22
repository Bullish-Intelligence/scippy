//! The cycle-aware query store and the evaluator budget.
//!
//! A query is a pure function of its key over the immutable file facts. The store records the
//! queries that are in progress and the ones that are final. A query that is asked for while it
//! is in progress closes a cycle: every member of the cycle gets the cyclic answer and that
//! answer becomes final, so the order of the questions cannot change it.
//!
//! The budget is outside every key. A result is stored only when the whole evaluation that
//! produced it fits the budget. The cost of a final answer is kept beside it, so reading a
//! cached answer charges the same deterministic cost as computing it: a warm cache cannot turn
//! a result that exceeds the budget into one that fits, or the reverse.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::Hash;

/// The deepest chain of answers an evaluation may follow.
pub(crate) const MAX_EVAL_DEPTH: u32 = 256;
/// The largest total cost of the answers an evaluation may read or compute.
pub(crate) const MAX_EVAL_WORK: u64 = 4_000_000;
/// The hard guard for the host call stack is the semantic depth limit itself: a call that
/// would nest one frame deeper already has a cost above `MAX_EVAL_DEPTH`.
const HARD_OPEN: usize = MAX_EVAL_DEPTH as usize;

/// The deterministic cost of an answer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Cost {
    pub depth: u32,
    pub work: u64,
}

impl Cost {
    pub const ONE: Cost = Cost { depth: 1, work: 1 };

    pub fn exceeds(self) -> bool {
        self.depth > MAX_EVAL_DEPTH || self.work > MAX_EVAL_WORK
    }
}

/// An answer that is final, with the cost that made it.
#[derive(Clone)]
struct Entry<V> {
    value: V,
    cost: Cost,
}

/// A query in progress. `low` is the lowest open place that its search reached.
struct OpenFrame {
    low: usize,
}

/// The child costs charged to one evaluation in progress.
#[derive(Default)]
struct EvalFrame {
    child_depth: u32,
    child_work: u64,
}

impl EvalFrame {
    fn charge(&mut self, cost: Cost) {
        self.child_depth = self.child_depth.max(cost.depth);
        self.child_work = self.child_work.saturating_add(cost.work);
    }

    fn cost(&self) -> Cost {
        Cost {
            depth: self.child_depth.saturating_add(1),
            work: self.child_work.saturating_add(1),
        }
    }
}

#[derive(Default)]
struct EvalState {
    frames: Vec<EvalFrame>,
    root: EvalFrame,
    limit: bool,
}

pub(crate) struct QueryStore<K, V> {
    done: RefCell<HashMap<K, Entry<V>>>,
    open_keys: RefCell<HashMap<K, usize>>,
    open_frames: RefCell<Vec<OpenFrame>>,
    eval: RefCell<EvalState>,
    computed: std::cell::Cell<usize>,
}

impl<K: Clone + Eq + Hash, V: Clone> QueryStore<K, V> {
    pub fn new() -> Self {
        Self {
            done: RefCell::default(),
            open_keys: RefCell::default(),
            open_frames: RefCell::default(),
            eval: RefCell::default(),
            computed: std::cell::Cell::new(0),
        }
    }

    #[allow(dead_code)]
    pub fn computed(&self) -> usize {
        self.computed.get()
    }

    pub fn limit_hit(&self) -> bool {
        self.eval.borrow().limit
    }

    /// Drop the budget of one top-level question. Completed answers stay.
    pub fn reset_budget(&self) {
        let mut eval = self.eval.borrow_mut();
        eval.frames.clear();
        eval.root = EvalFrame::default();
        eval.limit = false;
    }

    /// Drop every stored answer, for an evaluation stopped by a limit.
    pub fn clear_done(&self) {
        self.done.borrow_mut().clear();
        self.open_keys.borrow_mut().clear();
        self.open_frames.borrow_mut().clear();
    }

    /// Start one evaluation frame. `false` when the budget is already exhausted.
    pub fn begin_eval(&self) -> bool {
        let mut eval = self.eval.borrow_mut();
        if eval.limit || eval.frames.len() >= HARD_OPEN {
            eval.limit = true;
            return false;
        }
        eval.frames.push(EvalFrame::default());
        true
    }

    /// Finish the innermost evaluation frame and return its cost, without charging it yet.
    pub fn finish_eval(&self) -> Cost {
        let mut eval = self.eval.borrow_mut();
        let frame = eval.frames.pop().unwrap_or_default();
        let cost = frame.cost();
        if cost.exceeds() {
            eval.limit = true;
        }
        cost
    }

    /// Charge a cost to the innermost open evaluation frame, or to the root.
    pub fn charge(&self, cost: Cost) {
        let mut eval = self.eval.borrow_mut();
        if cost.exceeds() {
            eval.limit = true;
        }
        match eval.frames.last_mut() {
            Some(frame) => {
                frame.charge(cost);
                if frame.cost().exceeds() {
                    eval.limit = true;
                }
            }
            None => {
                eval.root.charge(cost);
                if eval.root.cost().exceeds() {
                    eval.limit = true;
                }
            }
        }
    }

    /// Finish one helper evaluation and charge it outward. Return whether a limit was hit.
    pub fn end_eval(&self) -> bool {
        let cost = self.finish_eval();
        self.charge(cost);
        self.limit_hit()
    }

    /// The answer for `key`: the stored answer, `cyclic` for a key that is on a cycle, or the
    /// answer that `compute` makes. A query whose evaluation exhausts the budget is not stored.
    pub fn get(&self, key: K, cyclic: V, compute: impl FnOnce() -> V) -> V {
        if let Some(entry) = self.done.borrow().get(&key).cloned() {
            self.charge(entry.cost);
            return entry.value;
        }
        if let Some(&at) = self.open_keys.borrow().get(&key) {
            {
                let mut frames = self.open_frames.borrow_mut();
                if let Some(top) = frames.last_mut() {
                    top.low = top.low.min(at);
                }
            }
            self.charge(Cost::ONE);
            return cyclic;
        }
        if !self.begin_eval() {
            return cyclic;
        }
        let me = {
            let mut frames = self.open_frames.borrow_mut();
            let me = frames.len();
            frames.push(OpenFrame { low: usize::MAX });
            self.open_keys.borrow_mut().insert(key.clone(), me);
            me
        };
        self.computed.set(self.computed.get() + 1);
        let computed = compute();
        let frame = {
            let mut frames = self.open_frames.borrow_mut();
            frames.pop().expect("an open query has a frame")
        };
        self.open_keys.borrow_mut().remove(&key);
        let cost = self.finish_eval();
        // A key on a cycle is provisional: its computation read the cyclic fallback. Keep it
        // out of the completed cache and return what it computed after handling the fallback.
        // The next question recomputes it, so its answer cannot depend on which member of the
        // cycle was asked first. A query that resolves a real target while handling the cycle
        // (a package that imports its own submodule) keeps that target.
        let on_cycle = frame.low <= me;
        if frame.low < me {
            let mut frames = self.open_frames.borrow_mut();
            if let Some(parent) = frames.last_mut() {
                parent.low = parent.low.min(frame.low);
            }
        }
        let limited = self.limit_hit() || cost.exceeds();
        if !limited && !on_cycle {
            self.done.borrow_mut().insert(
                key,
                Entry {
                    value: computed.clone(),
                    cost,
                },
            );
        }
        self.charge(cost);
        computed
    }
}

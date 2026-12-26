//! The store of answers, and the evaluator budget.
//!
//! A query is a pure function of its key over the immutable file facts. The store follows the
//! queries depth first. A query that no cycle touches is final when its computation ends.
//!
//! A query that needs itself has no such end. Its answer comes from rounds. In round 0 every query
//! of this kind holds the bottom answer. In round `n` it computes its answer from what the others
//! held in round `n - 1`. So what a query holds in a round depends on the query and the round only,
//! and not on the question that came first, or on the other queries that the store knows. The
//! rounds end when no answer changes. A query runs in a round only when an answer that it read has
//! changed.
//!
//! What the queries read in the last round shows the true cycles: the strongly connected parts of
//! the graph of reads. Their answers are then final. A query that only leads to a cycle is computed
//! once more, from the final answers.
//!
//! The budget is outside every key. The cost of a final answer is kept beside it, so reading an
//! answer charges the same cost as computing it. All members of a cycle have one cost: the deepest
//! chain that leaves the cycle, and the work of all members. A chain that is too long is too long
//! for every question, so the store keeps that answer too.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::hash::Hash;

/// The deepest chain of answers that an evaluation may follow. A cycle counts as one step.
pub(crate) const MAX_EVAL_DEPTH: u32 = 256;
/// The largest total cost of the answers that an evaluation may read or compute.
pub(crate) const MAX_EVAL_WORK: u64 = 4_000_000;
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

    const TOO_MUCH: Cost = Cost {
        depth: u32::MAX,
        work: u64::MAX,
    };

    /// The cost of a cycle, from the costs of its members.
    fn of_cycle(members: impl Iterator<Item = Cost>) -> Self {
        members.fold(Self::default(), |sum, one| Self {
            depth: sum.depth.max(one.depth),
            work: sum.work.saturating_add(one.work),
        })
    }
}

/// How the resolver answers the queries of a store.
pub(crate) trait Evaluator<K, V> {
    /// Compute the answer. A read of another query goes through the store.
    fn compute(&self, key: &K) -> V;
    /// The answer that a member of a cycle starts with.
    fn bottom(&self, key: &K) -> V;
    /// What the other members of a cycle read of the answer that a member holds. An answer that says
    /// only that the member found nothing yet has to read as the bottom answer. Else a failure on the
    /// way could go around the cycle and keep itself alive.
    fn shown(&self, key: &K, held: V) -> V;
    /// The answer of a member of a cycle after it ran again. `None` reports a limit.
    fn join(&self, key: &K, held: &V, new: V) -> Option<V>;
    /// The final answer of a member of a cycle.
    fn settled(&self, key: &K, held: V) -> V;
    /// How often the answer of a member may change, and the answer of a member that changes more
    /// often. `None` when the answers always come to an end.
    fn unstable(&self, key: &K) -> Option<(usize, V)>;
}

/// An answer that every question can use.
#[derive(Clone)]
struct Final<V> {
    /// `None` when the evaluation needs more than the budget.
    answer: Option<(V, Cost)>,
    /// No cycle is below the answer.
    grounded: bool,
}

/// A query in progress.
struct Open<K> {
    key: K,
    /// The lowest place of a query in progress that this one needs.
    low: usize,
    /// The number of waiting queries when this one started.
    waiting: usize,
    /// The query has read grounded answers only.
    grounded: bool,
}

/// The queries in progress, and the ones that have ended and wait for the end of their cycle.
struct Search<K, V> {
    path: Vec<Open<K>>,
    waiting: Vec<K>,
    /// The lowest place that each query in progress, or each waiting query, needs. A waiting query
    /// has its first answer too.
    seen: HashMap<K, (usize, Option<V>)>,
}

impl<K, V> Default for Search<K, V> {
    fn default() -> Self {
        Self {
            path: Vec::new(),
            waiting: Vec::new(),
            seen: HashMap::new(),
        }
    }
}

/// What a query that is not grounded holds in each round.
struct Row<K, V> {
    /// The rounds in which the answer changed, and the new answers. `None` is over the budget.
    steps: Vec<(u32, Option<V>)>,
    /// The last round that the store knows.
    round: u32,
    /// The rows that the last run read.
    reads: BTreeSet<K>,
    /// The answer stays, whatever the others hold.
    fixed: bool,
    /// The cost, when the rounds have ended. The answer then never changes again.
    cost: Option<Cost>,
}

impl<K, V> Row<K, V> {
    fn new(bottom: V) -> Self {
        Self {
            steps: vec![(0, Some(bottom))],
            round: 0,
            reads: BTreeSet::new(),
            fixed: false,
            cost: None,
        }
    }

    fn knows(&self, round: u32) -> bool {
        self.cost.is_some() || self.round >= round
    }

    fn at(&self, round: u32) -> &Option<V> {
        let after = self.steps.partition_point(|(r, _)| *r <= round);
        &self.steps[after - 1].1
    }

    fn last(&self) -> &(u32, Option<V>) {
        self.steps.last().expect("a row has round 0")
    }
}

/// A run of one row.
struct Run<K> {
    /// The round whose answers the run reads.
    round: u32,
    /// The members of the cycle, when the rounds have ended and the run is for the cost.
    part: Option<BTreeSet<K>>,
    reads: BTreeSet<K>,
    /// The rows that do not know the round yet.
    missing: BTreeSet<K>,
    /// The queries that have no row yet. They can be grounded.
    unknown: BTreeSet<K>,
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

/// Why an evaluation stopped.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Limit {
    /// The budget of the answer. It is the same for every question.
    Budget,
    /// The host call stack.
    Stack,
}

#[derive(Default)]
struct EvalState {
    frames: Vec<EvalFrame>,
    root: EvalFrame,
    limit: Option<Limit>,
}

pub(crate) struct QueryStore<K, V> {
    done: RefCell<HashMap<K, Final<V>>>,
    search: RefCell<Search<K, V>>,
    rows: RefCell<HashMap<K, Row<K, V>>>,
    run: RefCell<Option<Run<K>>>,
    eval: RefCell<EvalState>,
    /// How many evaluations may nest on the call stack.
    max_frames: Cell<usize>,
}

impl<K: Clone + Eq + Hash + Ord, V: Clone + PartialEq> QueryStore<K, V> {
    pub fn new() -> Self {
        Self {
            done: RefCell::default(),
            search: RefCell::default(),
            rows: RefCell::default(),
            run: RefCell::default(),
            eval: RefCell::default(),
            max_frames: Cell::new(MAX_EVAL_DEPTH as usize),
        }
    }

    /// Let evaluations nest deeper. The caller has a call stack for it.
    pub fn set_max_frames(&self, frames: usize) {
        self.max_frames.set(frames);
    }

    pub fn limit_hit(&self) -> bool {
        self.eval.borrow().limit.is_some()
    }

    /// Start a top-level question with a fresh budget. Final answers and rows stay. A question that a limit
    /// stopped can leave queries in progress behind: they go.
    pub fn reset(&self) {
        *self.eval.borrow_mut() = EvalState::default();
        *self.search.borrow_mut() = Search::default();
        *self.run.borrow_mut() = None;
    }

    /// Start one evaluation frame. `false` when the budget is already exhausted.
    pub fn begin_eval(&self) -> bool {
        let mut eval = self.eval.borrow_mut();
        if eval.limit.is_some() {
            return false;
        }
        if eval.frames.len() >= self.max_frames.get() {
            eval.limit = Some(Limit::Stack);
            return false;
        }
        eval.frames.push(EvalFrame::default());
        true
    }

    /// Finish the innermost evaluation frame and return its cost, without charging it yet.
    fn finish_eval(&self) -> Cost {
        let mut eval = self.eval.borrow_mut();
        let cost = eval.frames.pop().unwrap_or_default().cost();
        if cost.exceeds() {
            eval.limit.get_or_insert(Limit::Budget);
        }
        cost
    }

    /// Charge a cost to the innermost evaluation frame, or to the question.
    pub fn charge(&self, cost: Cost) {
        let mut eval = self.eval.borrow_mut();
        let frame = match eval.frames.last_mut() {
            Some(frame) => frame,
            None => &mut eval.root,
        };
        frame.charge(cost);
        if frame.cost().exceeds() {
            eval.limit.get_or_insert(Limit::Budget);
        }
    }

    /// Finish one helper evaluation and charge it outward. Return whether a limit was hit.
    pub fn end_eval(&self) -> bool {
        let cost = self.finish_eval();
        self.charge(cost);
        self.limit_hit()
    }

    fn over_budget(&self) {
        self.eval.borrow_mut().limit.get_or_insert(Limit::Budget);
    }

    /// Forget that the budget is exhausted. `false` when the call stack is.
    fn clear_budget(&self) -> bool {
        let mut eval = self.eval.borrow_mut();
        if eval.limit == Some(Limit::Budget) {
            eval.limit = None;
        }
        eval.limit.is_none()
    }

    /// The final answer for `key`, or what a cycle in progress holds for it. After a limit the
    /// value means nothing: the caller reads [`Self::limit_hit`].
    pub fn get(&self, key: K, eval: &impl Evaluator<K, V>) -> V {
        if self.limit_hit() {
            return eval.bottom(&key);
        }
        if self.run.borrow().is_some() {
            return self.read_row(&key, eval);
        }
        loop {
            let known = self.done.borrow().get(&key).cloned();
            if let Some(known) = known {
                return self.read_final(&key, known, eval);
            }
            if let Some(value) = self.read_unfinished(&key) {
                self.charge(Cost::ONE);
                return value.unwrap_or_else(|| eval.bottom(&key));
            }
            if !self.begin_eval() {
                return eval.bottom(&key);
            }
            let me = self.open(&key);
            let value = eval.compute(&key);
            let cost = self.finish_eval();
            if let Some(value) = self.close(me, &key, value, cost, eval) {
                return value;
            }
        }
    }

    fn read_final(&self, key: &K, known: Final<V>, eval: &impl Evaluator<K, V>) -> V {
        if let Some(reader) = self.search.borrow_mut().path.last_mut() {
            reader.grounded &= known.grounded;
        }
        match known.answer {
            Some((value, cost)) => {
                self.charge(cost);
                value
            }
            None => {
                self.over_budget();
                eval.bottom(key)
            }
        }
    }

    /// What a query in progress, or one that waits, holds. The query that reads it is then part of
    /// the same cycle.
    fn read_unfinished(&self, key: &K) -> Option<Option<V>> {
        let mut search = self.search.borrow_mut();
        let (low, value) = search.seen.get(key).cloned()?;
        if let Some(reader) = search.path.last_mut() {
            reader.low = reader.low.min(low);
        }
        Some(value)
    }

    fn open(&self, key: &K) -> usize {
        let mut search = self.search.borrow_mut();
        let me = search.path.len();
        let waiting = search.waiting.len();
        search.seen.insert(key.clone(), (me, None));
        search.path.push(Open {
            key: key.clone(),
            low: usize::MAX,
            waiting,
            grounded: true,
        });
        me
    }

    /// End a query. `None` when its cycles are final now and it has to run again.
    fn close(
        &self,
        me: usize,
        key: &K,
        value: V,
        cost: Cost,
        eval: &impl Evaluator<K, V>,
    ) -> Option<V> {
        let mut search = self.search.borrow_mut();
        let open = search.path.pop().expect("the query is in progress");
        if open.low == usize::MAX {
            search.seen.remove(key);
            drop(search);
            let limit = self.eval.borrow().limit;
            if limit == Some(Limit::Stack) {
                return Some(value);
            }
            let answer = limit.is_none().then_some((value, cost));
            let grounded = open.grounded;
            // The rounds of a cycle inside the query can have answered it already.
            let known = self
                .done
                .borrow_mut()
                .entry(key.clone())
                .or_insert(Final { answer, grounded })
                .clone();
            return Some(self.read_final(key, known, eval));
        }
        // What the query read is half made, so a budget that it exceeded says nothing.
        if !self.clear_budget() {
            return Some(value);
        }
        search.waiting.push(key.clone());
        if open.low < me {
            // A part of a cycle that began before this query.
            search
                .seen
                .insert(key.clone(), (open.low, Some(value.clone())));
            if let Some(reader) = search.path.last_mut() {
                reader.low = reader.low.min(open.low);
            }
            drop(search);
            self.charge(Cost::ONE);
            return Some(value);
        }
        let members = search.waiting.split_off(open.waiting);
        for member in &members {
            search.seen.remove(member);
        }
        drop(search);
        if self.settle(&members, eval) {
            None
        } else {
            Some(value)
        }
    }

    /// Give final answers to the cycles that the queries `members` lead to. None of them is
    /// grounded. `false` when the call stack stopped it.
    fn settle(&self, members: &[K], eval: &impl Evaluator<K, V>) -> bool {
        let mut set = BTreeSet::new();
        for key in members {
            self.add_row(key, eval);
            set.insert(key.clone());
        }
        // The queries in progress lead to the members, so they are not grounded either.
        for open in &self.search.borrow().path {
            self.add_row(&open.key, eval);
        }
        if !self.run_rounds(&mut set, eval) {
            return false;
        }
        let rows = self.rows.borrow();
        let keys: Vec<K> = set.into_iter().filter(|k| rows[k].cost.is_none()).collect();
        let places: HashMap<&K, usize> = keys.iter().zip(0..).collect();
        let reads: Vec<Vec<usize>> = keys
            .iter()
            .map(|k| rows[k].reads.iter().filter_map(|r| places.get(r).copied()))
            .map(Iterator::collect)
            .collect();
        drop(rows);
        for part in cycles_of(&reads) {
            let cyclic = part.len() > 1 || reads[part[0]].contains(&part[0]);
            let part: BTreeSet<K> = part.into_iter().map(|p| keys[p].clone()).collect();
            if !self.end_rows(&part, eval) {
                return false;
            }
            if cyclic {
                part.iter().for_each(|key| self.make_final(key, eval));
            }
        }
        // Final answers can lead a query to itself where the rounds did not. It keeps the answer of
        // the rounds.
        if !members.iter().any(|k| self.done.borrow().contains_key(k)) && keys.is_empty() {
            members.iter().for_each(|key| self.make_final(key, eval));
        }
        true
    }

    fn add_row(&self, key: &K, eval: &impl Evaluator<K, V>) {
        self.rows
            .borrow_mut()
            .entry(key.clone())
            .or_insert_with(|| Row::new(eval.bottom(key)));
    }

    /// The answer of a row whose rounds have ended is final.
    fn make_final(&self, key: &K, eval: &impl Evaluator<K, V>) {
        let rows = self.rows.borrow();
        let row = &rows[key];
        let cost = row.cost.expect("the rounds have ended");
        let answer = match &row.last().1 {
            Some(value) if !cost.exceeds() => Some((eval.settled(key, value.clone()), cost)),
            _ => None,
        };
        self.done.borrow_mut().entry(key.clone()).or_insert(Final {
            answer,
            grounded: false,
        });
    }

    /// Run the rounds until no row changes. The rows that they read join the set.
    fn run_rounds(&self, set: &mut BTreeSet<K>, eval: &impl Evaluator<K, V>) -> bool {
        let mut round = 0;
        loop {
            round += 1;
            let mut open: Vec<(K, u32)> = set.iter().map(|k| (k.clone(), round)).collect();
            while let Some((key, target)) = open.last().cloned() {
                match self.advance(&key, target, eval) {
                    Some(missing) if missing.is_empty() => {
                        open.pop();
                    }
                    Some(missing) => {
                        let before = self.rows.borrow()[&key].round;
                        open.extend(missing.into_iter().map(|k| (k, before)));
                    }
                    None => return false,
                }
            }
            let rows = self.rows.borrow();
            let mut found = BTreeSet::new();
            let mut quiet = true;
            for row in set.iter().map(|k| &rows[k]) {
                quiet &= row.last().0 < round;
                for read in &row.reads {
                    quiet &= rows[read].last().0 < round;
                    if rows[read].cost.is_none() && !set.contains(read) {
                        found.insert(read.clone());
                    }
                }
            }
            if quiet && found.is_empty() {
                return true;
            }
            set.append(&mut found);
        }
    }

    /// Bring a row to the round `target`. Return the rows that have to reach the present round of
    /// this one first, or `None` when the call stack stopped it.
    fn advance(&self, key: &K, target: u32, eval: &impl Evaluator<K, V>) -> Option<BTreeSet<K>> {
        loop {
            let (now, held) = {
                let mut rows = self.rows.borrow_mut();
                let row = &rows[key];
                if row.knows(target) {
                    return Some(BTreeSet::new());
                }
                let now = row.round;
                let late = |k: &&K| !rows[*k].knows(now);
                let missing: BTreeSet<K> = row.reads.iter().filter(late).cloned().collect();
                if !row.fixed && !missing.is_empty() {
                    return Some(missing);
                }
                let changed = |k: &K| rows[k].steps.iter().any(|(r, _)| *r == now);
                if row.fixed || now > 0 && !row.reads.iter().any(changed) {
                    rows.get_mut(key).expect("a row").round += 1;
                    continue;
                }
                (now, row.last().1.clone())
            };
            let (new, _, run) = self.run(key, now, None, eval)?;
            if !run.unknown.is_empty() {
                for key in &run.unknown {
                    self.meet(key, eval)?;
                }
                continue;
            }
            if !run.missing.is_empty() {
                return Some(run.missing);
            }
            let mut rows = self.rows.borrow_mut();
            let row = rows.get_mut(key).expect("a row");
            row.round += 1;
            row.reads = run.reads;
            let mut new = match (held, new) {
                (Some(held), Some(new)) => eval.join(key, &held, new),
                _ => None,
            };
            if new == row.last().1 {
                continue;
            }
            if let Some((_, last)) = eval
                .unstable(key)
                .filter(|(most, _)| row.steps.len() > *most)
            {
                new = Some(last);
                row.fixed = true;
            }
            row.fixed |= new.is_none();
            row.steps.push((row.round, new));
        }
    }

    /// Compute a row from the answers of one round. No answer: the run exceeds the budget. `None`:
    /// the call stack stopped it.
    fn run(
        &self,
        key: &K,
        round: u32,
        part: Option<BTreeSet<K>>,
        eval: &impl Evaluator<K, V>,
    ) -> Option<(Option<V>, Cost, Run<K>)> {
        if !self.begin_eval() {
            return None;
        }
        *self.run.borrow_mut() = Some(Run {
            round,
            part,
            reads: BTreeSet::new(),
            missing: BTreeSet::new(),
            unknown: BTreeSet::new(),
        });
        let value = eval.compute(key);
        let run = self.run.borrow_mut().take().expect("a row runs");
        let cost = self.finish_eval();
        let value = (!self.limit_hit()).then_some(value);
        self.clear_budget().then_some((value, cost, run))
    }

    /// What a run reads for `key`.
    fn read_row(&self, key: &K, eval: &impl Evaluator<K, V>) -> V {
        let known = self.done.borrow().get(key).cloned();
        if let Some(known) = known.filter(|k| k.grounded) {
            match known.answer {
                Some((value, cost)) => {
                    self.charge(cost);
                    return value;
                }
                None => self.over_budget(),
            }
            return eval.bottom(key);
        }
        let mut run = self.run.borrow_mut();
        let run = run.as_mut().expect("a row runs");
        let rows = self.rows.borrow();
        let Some(row) = rows.get(key) else {
            run.unknown.insert(key.clone());
            return eval.bottom(key);
        };
        run.reads.insert(key.clone());
        if run.part.is_none() && !row.knows(run.round) {
            run.missing.insert(key.clone());
            return eval.bottom(key);
        }
        self.charge(match &run.part {
            Some(part) if !part.contains(key) => row.cost.unwrap_or(Cost::ONE),
            _ => Cost::ONE,
        });
        match row.at(run.round) {
            Some(held) => eval.shown(key, held.clone()),
            None => {
                self.over_budget();
                eval.bottom(key)
            }
        }
    }

    /// Find out whether a query that a run met for the first time is grounded, and give it a row if
    /// not. This is a question of its own: it can lead back to the queries in progress.
    fn meet(&self, key: &K, eval: &impl Evaluator<K, V>) -> Option<()> {
        if !self.done.borrow().contains_key(key) {
            if !self.begin_eval() {
                return None;
            }
            let search = self.search.take();
            self.get(key.clone(), eval);
            self.search.replace(search);
            self.finish_eval();
            if !self.clear_budget() {
                return None;
            }
        }
        if !self.done.borrow()[key].grounded {
            self.add_row(key, eval);
        }
        Some(())
    }

    /// The rounds of the rows of `part` have ended: find their cost.
    fn end_rows(&self, part: &BTreeSet<K>, eval: &impl Evaluator<K, V>) -> bool {
        let mut costs = Vec::new();
        for key in part {
            let Some((value, cost, _)) = self.run(key, u32::MAX, Some(part.clone()), eval) else {
                return false;
            };
            costs.push(if value.is_some() {
                cost
            } else {
                Cost::TOO_MUCH
            });
        }
        let cost = Cost::of_cycle(costs.into_iter());
        let mut rows = self.rows.borrow_mut();
        for key in part {
            let row = rows.get_mut(key).expect("a row");
            row.cost = Some(cost);
            row.reads.clear();
        }
        true
    }
}

/// The true cycles among the members, and the members that are in none, each alone. A part comes
/// after the parts that it reads. This is the search of Tarjan for strongly connected parts.
fn cycles_of(reads: &[Vec<usize>]) -> Vec<Vec<usize>> {
    const NEW: usize = usize::MAX;
    let mut order = vec![NEW; reads.len()];
    let mut low = vec![NEW; reads.len()];
    let mut ended = vec![false; reads.len()];
    let mut waiting: Vec<usize> = Vec::new();
    let mut parts = Vec::new();
    let mut count = 0;
    for start in 0..reads.len() {
        if order[start] != NEW {
            continue;
        }
        let mut path: Vec<(usize, usize)> = vec![(start, 0)];
        while let Some((at, next)) = path.pop() {
            if next == 0 {
                order[at] = count;
                low[at] = count;
                count += 1;
                waiting.push(at);
            } else {
                let child = reads[at][next - 1];
                if !ended[child] {
                    low[at] = low[at].min(low[child]);
                }
            }
            if let Some(&child) = reads[at].get(next) {
                path.push((at, next + 1));
                if order[child] == NEW {
                    path.push((child, 0));
                }
                continue;
            }
            if low[at] == order[at] {
                let first = waiting.iter().rposition(|w| *w == at);
                let part = waiting.split_off(first.expect("the member waits"));
                part.iter().for_each(|p| ended[*p] = true);
                parts.push(part);
            }
        }
    }
    parts
}

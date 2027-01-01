//! The names at the top level of a module: what they mean after all imports.
//!
//! A name of a module either has bindings there, or comes through a star import. An import leads to
//! a name of another module, so the names form a graph, and modules that import each other form
//! cycles in it. This is a search in a graph, not an evaluation: it takes linear time, needs no
//! call stack, and has no limit.
//!
//! The names of one cycle have one answer. An import inside the cycle brings a name that another
//! import of the cycle has to find first, so it adds nothing of its own. What the cycle can mean is
//! what its imports find outside the cycle, together. Which one of several wins depends on the
//! module that the program loads first, so the answer is then ambiguous. A cycle that finds nothing
//! has the reason `cyclic` when the code binds the name in it. Star imports alone bind nothing: the
//! name is then not in the module, and the search goes on elsewhere.

use std::cell::RefCell;
use std::collections::HashMap;

use crate::facts::Binding;
use crate::inventory::FileId;
use crate::outcome::{DefId, Outcome, Reason};
use crate::paths::Located;
use crate::resolver::{Reached, Resolver, Settled};
use crate::store::Cost;

/// A name of a module, in a namespace.
type Name = (FileId, String, u8);

/// The answers for the names that a search has ended.
pub(crate) type Names = RefCell<HashMap<Name, Outcome>>;

/// Where a binding leads.
enum Step {
    End(Outcome),
    /// A name of another module. A file below that module can have the name too.
    Name(Name),
}

/// The names that one name needs.
enum Needs {
    /// All bindings of the name count.
    Bindings(Vec<Step>),
    /// The star imports, last one first. The first one that has the name counts.
    Stars(Vec<Name>),
}

impl Needs {
    /// The name can be anything: no binding of it is certain.
    fn any() -> Self {
        Self::Bindings(vec![Step::End(Outcome::no(Reason::GlobImportInFile))])
    }
}

/// A name in the middle of its search.
struct Visit {
    name: Name,
    needs: Needs,
    next: usize,
    /// The place in the order of the visits, and the lowest place that the name leads back to.
    place: usize,
    low: usize,
    /// The number of waiting names when this one started.
    waiting: usize,
    /// What the search found outside the cycle.
    found: Vec<Outcome>,
}

impl Resolver<'_> {
    /// The declaration itself, or what an import brings, in the value namespace.
    pub fn follow(&self, id: DefId) -> Outcome {
        self.follow_ns(id, 0)
    }

    pub fn follow_ns(&self, id: DefId, namespace: u8) -> Outcome {
        if self.limit_hit() {
            return Outcome::no(Reason::TooDeep);
        }
        match self.step(id, namespace) {
            Step::End(outcome) => outcome,
            Step::Name(name) => {
                let found = self.top_member_ns(name.0, &name.1, namespace);
                self.or_child(found, &name)
            }
        }
    }

    /// A file below a module has the name that the module itself does not have.
    fn or_child(&self, found: Outcome, (unit, name, _): &Name) -> Outcome {
        match found {
            Outcome::Unresolved(Reason::NameNotInModule | Reason::Cyclic) => self
                .child_module(*unit, name)
                .map_or(found, Outcome::module),
            found => found,
        }
    }

    fn step(&self, id: DefId, namespace: u8) -> Step {
        let Binding::Imported(import) = &self.def(id).binding else {
            return Step::End(Outcome::Resolved(crate::outcome::Target::Entity(
                self.entity_of(id),
            )));
        };
        let unit = match self.locate(id.file, &import.module) {
            Located::File(unit) => unit,
            Located::Outside(outside) => {
                let outside = outside.named(import.item.clone());
                return Step::End(Outcome::Resolved(crate::outcome::Target::Outside(outside)));
            }
            Located::Missing => return Step::End(Outcome::no(Reason::ModuleNotFound)),
            Located::Folder(dir) => {
                return Step::End(self.in_folder(&dir, import.item.as_deref()));
            }
        };
        match &import.item {
            Some(item) => Step::Name((unit, item.clone(), namespace)),
            None => Step::End(Outcome::module(unit)),
        }
    }

    /// A name that the top level of a module binds. The rule is the one of [`Self::bindings_ns`].
    pub fn top_member(&self, unit: FileId, name: &str) -> Outcome {
        self.top_member_ns(unit, name, 0)
    }

    pub fn top_member_ns(&self, unit: FileId, name: &str, namespace: u8) -> Outcome {
        if self.limit_hit() {
            return Outcome::no(Reason::TooDeep);
        }
        self.queries.charge(Cost::ONE);
        let name = (unit, name.to_owned(), namespace);
        let known = self.names.borrow().get(&name).cloned();
        let outcome = known.unwrap_or_else(|| self.search_names(name));
        if self.limit_hit() {
            Outcome::no(Reason::TooDeep)
        } else {
            outcome
        }
    }

    fn needs(&self, (unit, name, namespace): &Name) -> Needs {
        // The members of a unit of several files are the declarations of all of them. Its imports
        // and star imports serve one file each.
        let own: Vec<DefId> = match self.units {
            Some(units) => self.unit_defs(units, *unit, name, *namespace).collect(),
            None => self.top_defs(*unit, name, *namespace).collect(),
        };
        if own.is_empty() {
            let mut stars = Vec::new();
            let globs = match self.units {
                Some(_) => &[],
                None => self.facts(*unit).globs.as_slice(),
            };
            for glob in globs.iter().rev() {
                // A star import from outside the project can bring the name: the search ends.
                let Located::File(next) = self.locate(*unit, &glob.module) else {
                    break;
                };
                if self.brings(next, name) {
                    let place = globs.iter().position(|g| std::ptr::eq(g, glob));
                    if stars.is_empty()
                        && place.is_some_and(|p| self.unsure(*unit, p, next, name, false))
                    {
                        return Needs::any();
                    }
                    stars.push((next, name.clone(), *namespace));
                }
            }
            // A mirror can have any name, so a search through star imports ends there.
            if stars.is_empty() && self.facts(*unit).open {
                return Needs::any();
            }
            return Needs::Stars(stars);
        }
        if self.replaced_perhaps(*unit, &own, name) {
            return Needs::any();
        }
        Needs::Bindings(
            own.into_iter()
                .map(|id| self.step(id, *namespace))
                .collect(),
        )
    }

    /// Find the name and every name that it needs, depth first. A name that leads back to a name in
    /// progress waits for the end of its cycle, as in the search of Tarjan for strongly connected
    /// parts.
    fn search_names(&self, start: Name) -> Outcome {
        let mut places: HashMap<Name, usize> = HashMap::new();
        let mut waiting: Vec<Visit> = Vec::new();
        let mut path: Vec<Visit> = Vec::new();
        let mut count = 0;
        let mut enter = |path: &mut Vec<Visit>,
                         places: &mut HashMap<Name, usize>,
                         waiting: usize,
                         name: Name| {
            places.insert(name.clone(), count);
            path.push(Visit {
                needs: self.needs(&name),
                name,
                next: 0,
                place: count,
                low: count,
                waiting,
                found: Vec::new(),
            });
            count += 1;
        };
        enter(&mut path, &mut places, 0, start.clone());
        while let Some(visit) = path.last_mut() {
            if let Some(needed) = self.advance(visit) {
                match places.get(&needed) {
                    Some(place) => {
                        visit.low = visit.low.min(*place);
                        self.add_cyclic(visit, &needed);
                    }
                    None => enter(&mut path, &mut places, waiting.len(), needed),
                }
                continue;
            }
            let visit = path.pop().expect("a visit is open");
            let (name, low) = (visit.name.clone(), visit.low);
            let root = visit.low == visit.place;
            let from = visit.waiting;
            waiting.push(visit);
            if !root {
                let reader = path.last_mut().expect("a cycle has a first name");
                reader.low = reader.low.min(low);
                self.add_cyclic(reader, &name);
                continue;
            }
            self.end_names(waiting.split_off(from), &mut places);
            if let Some(reader) = path.last_mut() {
                // The reader now finds the answer.
                reader.next -= 1;
            }
        }
        let names = self.names.borrow();
        names.get(&start).cloned().expect("the search ended")
    }

    /// Go through the needs of a name. Return a name that the search has not ended yet.
    fn advance(&self, visit: &mut Visit) -> Option<Name> {
        loop {
            let at = visit.next;
            visit.next += 1;
            match &visit.needs {
                Needs::Bindings(steps) => match steps.get(at)? {
                    Step::End(outcome) => visit.found.push(outcome.clone()),
                    Step::Name(name) => match self.names.borrow().get(name) {
                        Some(found) => visit.found.push(self.or_child(found.clone(), name)),
                        None => return self.wait(visit, at),
                    },
                },
                Needs::Stars(names) => match self.names.borrow().get(names.get(at)?) {
                    Some(Outcome::Unresolved(Reason::NameNotInModule)) => {}
                    Some(found) => {
                        visit.found.push(found.clone());
                        visit.next = usize::MAX;
                        return None;
                    }
                    None => return self.wait(visit, at),
                },
            }
        }
    }

    /// Return the needed name at `at`. The search comes back to it when it has the answer.
    fn wait(&self, visit: &Visit, at: usize) -> Option<Name> {
        match &visit.needs {
            Needs::Bindings(steps) => match steps.get(at)? {
                Step::Name(name) => Some(name.clone()),
                Step::End(_) => None,
            },
            Needs::Stars(names) => names.get(at).cloned(),
        }
    }

    /// The name needs another name of its own cycle.
    fn add_cyclic(&self, visit: &mut Visit, needed: &Name) {
        if matches!(visit.needs, Needs::Bindings(_))
            && let Some(child) = self.child_module(needed.0, &needed.1)
        {
            visit.found.push(Outcome::module(child));
        }
    }

    /// The names of `cycle` need no other name: give them their answer.
    fn end_names(&self, mut cycle: Vec<Visit>, places: &mut HashMap<Name, usize>) {
        cycle.sort_by(|a, b| a.name.cmp(&b.name));
        let bound = cycle.iter().any(|v| matches!(v.needs, Needs::Bindings(_)));
        let found: Vec<Outcome> = cycle.iter().flat_map(|v| v.found.iter().cloned()).collect();
        let outcome = if found.is_empty() {
            Outcome::no(if bound {
                Reason::Cyclic
            } else {
                Reason::NameNotInModule
            })
        } else if bound || found.len() > 1 {
            let mut reached = Reached::default();
            found.into_iter().for_each(|one| reached.add(one));
            match reached.settle(self) {
                Settled::Answer(outcome) => outcome,
                Settled::Failed(reason) => Outcome::no(reason),
            }
        } else {
            found.into_iter().next().expect("one answer")
        };
        let mut names = self.names.borrow_mut();
        for visit in cycle {
            places.remove(&visit.name);
            names.insert(visit.name, outcome.clone());
        }
    }
}

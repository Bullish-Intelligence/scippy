//! Names that a module has in some builds only, and modules that can have any name.
//!
//! A mirror says both about itself. A lookup takes such a name only where the code can reach nothing
//! else: with another source of the name, which one the code reaches depends on the build.

use std::collections::HashSet;

use crate::facts::{ANY, ScopeId};
use crate::inventory::FileId;
use crate::outcome::DefId;
use crate::paths::Located;
use crate::resolver::Resolver;

/// How a module has a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Has {
    No,
    Perhaps,
    Surely,
}

impl Resolver<'_> {
    /// The declaration is one that only some builds have.
    pub(crate) fn is_optional(&self, id: DefId) -> bool {
        let optional = &self.facts(id.file()).optional;
        !optional.is_empty() && optional.contains(&self.def(id).name_span.start)
    }

    fn has(&self, unit: FileId, name: &str, seen: &mut HashSet<FileId>) -> Has {
        if !seen.insert(unit) {
            return Has::No;
        }
        let mut own = self.top_defs(unit, name, ANY).peekable();
        if own.peek().is_some() {
            return match own.all(|id| self.is_optional(id)) {
                true => Has::Perhaps,
                false => Has::Surely,
            };
        }
        if self.facts(unit).open {
            return Has::Perhaps;
        }
        for glob in self.facts(unit).globs.iter().rev() {
            if let Located::File(next) = self.locate(unit, &glob.module)
                && self.brings(next, name)
            {
                let has = self.has(next, name, seen);
                if has != Has::No {
                    return has;
                }
            }
        }
        Has::No
    }

    fn perhaps(&self, unit: FileId, name: &str) -> bool {
        self.inventory().has_mirrors() && self.has(unit, name, &mut HashSet::new()) == Has::Perhaps
    }

    /// The star import at `place` of `file` brings the name of `unit` only perhaps, and without it
    /// the name is something else: what an earlier star brings, or the `other` that the caller
    /// knows.
    pub(crate) fn unsure(
        &self,
        file: FileId,
        place: usize,
        unit: FileId,
        name: &str,
        other: bool,
    ) -> bool {
        if !self.perhaps(unit, name) {
            return false;
        }
        let earlier = &self.facts(file).globs[..place];
        other
            || earlier.iter().any(|glob| {
                let Located::File(next) = self.locate(file, &glob.module) else {
                    return true;
                };
                self.brings(next, name) && self.has(next, name, &mut HashSet::new()) != Has::No
            })
    }

    /// A later star import of `file` can replace these bindings of the name, in some builds or in
    /// a way that is not known.
    pub(crate) fn replaced_perhaps(&self, file: FileId, bindings: &[DefId], name: &str) -> bool {
        if !self.inventory().has_mirrors() {
            return false;
        }
        let facts = self.facts(file);
        let of_module = bindings
            .iter()
            .filter(|id| id.file() == file && self.def(**id).scope == ScopeId::ROOT);
        let Some(last) = of_module.map(|id| self.def(*id).name_span.start).max() else {
            return false;
        };
        let later = facts.globs.iter().filter(|g| g.whole.start > last);
        later.into_iter().any(|glob| {
            let found = self.locate(file, &glob.module);
            matches!(found, Located::File(unit) if self.brings(unit, name) && self.perhaps(unit, name))
        })
    }
}

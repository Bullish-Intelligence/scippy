//! The classes of a project, and which method overrides which.

use std::collections::{BTreeMap, BTreeSet};

use scippy_model::{EntityId, Target};

/// The supertypes and the methods of the classes.
#[derive(Default)]
pub(crate) struct Hierarchy {
    /// The supertypes that the heads of a class name, in source order.
    supertypes: BTreeMap<EntityId, Vec<Target>>,
    /// The methods of a class by name. The first declaration of a name counts.
    methods: BTreeMap<EntityId, BTreeMap<String, EntityId>>,
    /// The methods that a method implements and that its pack names one by one.
    implemented: BTreeMap<EntityId, BTreeSet<EntityId>>,
}

impl Hierarchy {
    /// Record that `class` names `supertype` in its head. A class that names its own symbol
    /// names an earlier declaration of the name (`class A(A)`), and that is no supertype.
    pub fn add_supertype(&mut self, class: EntityId, supertype: Target) {
        let list = self.supertypes.entry(class).or_default();
        if supertype != Target::Entity(class) && !list.contains(&supertype) {
            list.push(supertype);
        }
    }

    pub fn add_method(&mut self, class: EntityId, name: &str, method: EntityId) {
        let methods = self.methods.entry(class).or_default();
        methods.entry(name.to_owned()).or_insert(method);
    }

    /// Record that `method` implements `base`, with no rule of names or supertypes.
    pub fn add_implementation(&mut self, method: EntityId, base: EntityId) {
        if method != base {
            self.implemented.entry(method).or_default().insert(base);
        }
    }

    fn supertypes(&self, class: EntityId) -> impl Iterator<Item = EntityId> {
        let targets = self.supertypes.get(&class).into_iter().flatten();
        targets.filter_map(|target| match target {
            Target::Entity(id) => Some(*id),
            Target::Outside(_) => None,
        })
    }

    /// Each method with the methods that it overrides: the nearest one on each branch of the
    /// supertypes of its class.
    pub fn overrides(&self) -> BTreeMap<EntityId, BTreeSet<EntityId>> {
        let mut out = self.implemented.clone();
        for (class, methods) in &self.methods {
            for (name, method) in methods {
                let mut found = BTreeSet::new();
                // A class can inherit one class on two branches. Visit it once.
                let mut seen = BTreeSet::from([*class]);
                for supertype in self.supertypes(*class) {
                    self.nearest(supertype, name, &mut seen, &mut found);
                }
                found.remove(method);
                if !found.is_empty() {
                    out.entry(*method).or_default().extend(found);
                }
            }
        }
        out
    }

    fn nearest(
        &self,
        class: EntityId,
        name: &str,
        seen: &mut BTreeSet<EntityId>,
        found: &mut BTreeSet<EntityId>,
    ) {
        if !seen.insert(class) {
            return;
        }
        if let Some(method) = self.methods.get(&class).and_then(|m| m.get(name)) {
            found.insert(*method);
            return;
        }
        for supertype in self.supertypes(class) {
            self.nearest(supertype, name, seen, found);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn id(n: u32) -> EntityId {
        EntityId(n)
    }

    /// The classes 0..n, where `bases` gives (class, base), and `methods` gives (class, method)
    /// for methods with the name `m`.
    fn hierarchy(bases: &[(u32, u32)], methods: &[(u32, u32)]) -> Hierarchy {
        let mut h = Hierarchy::default();
        for (class, base) in bases {
            h.add_supertype(id(*class), Target::Entity(id(*base)));
        }
        for (class, method) in methods {
            h.add_method(id(*class), "m", id(*method));
        }
        h
    }

    fn overrides(h: &Hierarchy, method: u32) -> Vec<u32> {
        let all = h.overrides();
        let bases = all.get(&id(method)).into_iter().flatten();
        bases.map(|b| b.0).collect()
    }

    #[test]
    fn a_method_overrides_the_nearest_one_on_each_branch() {
        // 3(2), 2(1), 1(0): the method of 2 is missing.
        let h = hierarchy(&[(3, 2), (2, 1), (1, 0)], &[(0, 10), (1, 11), (3, 13)]);
        assert_eq!(overrides(&h, 13), [11]);
        assert_eq!(overrides(&h, 11), [10]);
        assert_eq!(overrides(&h, 10), [0; 0]);
        // A diamond gives its top once.
        let h = hierarchy(&[(3, 1), (3, 2), (1, 0), (2, 0)], &[(0, 10), (3, 13)]);
        assert_eq!(overrides(&h, 13), [10]);
        let h = hierarchy(&[(3, 1), (3, 2)], &[(1, 11), (2, 12), (3, 13)]);
        assert_eq!(overrides(&h, 13), [11, 12]);
    }

    #[test]
    fn a_cycle_ends_and_a_class_is_not_its_own_supertype() {
        let h = hierarchy(&[(0, 1), (1, 0), (0, 0)], &[(0, 10), (1, 11)]);
        assert_eq!(overrides(&h, 10), [11]);
        assert_eq!(overrides(&h, 11), [10]);
        assert_eq!(h.supertypes(id(0)).count(), 1);
    }
}

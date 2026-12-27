//! The classes of a project: which class owns a member, and which method overrides which.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use scippy_model::{EntityId, Target};

/// A union has at most this many candidates.
const UNION_CAP: usize = 4;

/// The supertypes and the members of the classes.
#[derive(Default)]
pub(crate) struct Hierarchy {
    /// The supertypes that the heads of a class name, in source order.
    supertypes: BTreeMap<EntityId, Vec<Target>>,
    /// The methods of a class by name. The first declaration of a name counts.
    methods: BTreeMap<EntityId, BTreeMap<String, EntityId>>,
    members: HashMap<EntityId, Member>,
}

struct Member {
    class: EntityId,
    name: String,
    is_method: bool,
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

    /// Record a member of `class`: a method, an attribute, or a property.
    pub fn add_member(&mut self, class: EntityId, name: &str, member: EntityId, is_method: bool) {
        if is_method {
            let methods = self.methods.entry(class).or_default();
            methods.entry(name.to_owned()).or_insert(member);
        }
        let known = self.members.entry(member).or_insert_with(|| Member {
            class,
            name: name.to_owned(),
            is_method,
        });
        known.is_method |= is_method;
    }

    fn supertypes(&self, class: EntityId) -> impl Iterator<Item = EntityId> {
        let targets = self.supertypes.get(&class).into_iter().flatten();
        targets.filter_map(|target| match target {
            Target::Entity(id) => Some(*id),
            Target::Outside(_) => None,
        })
    }

    /// Every direct or indirect supertype of `class` in the project. A cycle ends.
    fn ancestors(&self, class: EntityId) -> BTreeSet<EntityId> {
        let mut seen = BTreeSet::new();
        let mut todo: Vec<EntityId> = self.supertypes(class).collect();
        while let Some(next) = todo.pop() {
            if seen.insert(next) {
                todo.extend(self.supertypes(next));
            }
        }
        seen
    }

    /// Say whether the candidates of a reference can be one union: the object has one of several
    /// types, and each candidate is the member of one of them.
    ///
    /// - There are [`UNION_CAP`] candidates at most.
    /// - Every candidate is a member of a class of the project, and no two of one class. Two of
    ///   one class are a shadowed member.
    /// - When two of the classes are related, the candidates are an override chain: methods of one
    ///   name, and one class is a base of all the others. Related attributes are no union.
    pub fn is_union(&self, candidates: &[Target]) -> bool {
        if candidates.len() < 2 || candidates.len() > UNION_CAP {
            return false;
        }
        let member = |target: &Target| match target {
            Target::Entity(id) => self.members.get(id),
            Target::Outside(_) => None,
        };
        let Some(members) = candidates.iter().map(member).collect::<Option<Vec<_>>>() else {
            return false;
        };
        let classes: BTreeSet<EntityId> = members.iter().map(|m| m.class).collect();
        if classes.len() != candidates.len() {
            return false;
        }
        let above: BTreeMap<EntityId, BTreeSet<EntityId>> =
            classes.iter().map(|c| (*c, self.ancestors(*c))).collect();
        let related = |class: &EntityId, base: &EntityId| above[class].contains(base);
        if !classes
            .iter()
            .any(|a| classes.iter().any(|b| related(a, b)))
        {
            return true;
        }
        members
            .iter()
            .all(|m| m.is_method && m.name == members[0].name)
            && classes
                .iter()
                .any(|top| classes.iter().all(|c| c == top || related(c, top)))
    }

    /// Each method with the methods that it overrides: the nearest one on each branch of the
    /// supertypes of its class.
    pub fn overrides(&self) -> BTreeMap<EntityId, BTreeSet<EntityId>> {
        let mut out: BTreeMap<EntityId, BTreeSet<EntityId>> = BTreeMap::new();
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
            h.add_member(id(*class), "m", id(*method), true);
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

    fn is_union(h: &Hierarchy, candidates: &[u32]) -> bool {
        let targets: Vec<Target> = candidates.iter().map(|c| Target::Entity(id(*c))).collect();
        h.is_union(&targets)
    }

    #[test]
    fn a_union_has_one_member_of_each_class() {
        let mut h = hierarchy(&[], &[(0, 10), (1, 11), (2, 12), (3, 13), (4, 14)]);
        assert!(is_union(&h, &[10, 11]));
        assert!(is_union(&h, &[10, 11, 12, 13]));
        assert!(!is_union(&h, &[10, 11, 12, 13, 14]), "too many");
        assert!(!is_union(&h, &[10]));
        assert!(!is_union(&h, &[10, 99]), "no member");
        h.add_member(id(0), "x", id(20), false);
        assert!(!is_union(&h, &[10, 20]), "one class");
        assert!(!h.is_union(&[
            Target::Entity(id(10)),
            Target::Outside(scippy_model::OutsideId(0))
        ]));
    }

    #[test]
    fn related_classes_are_a_union_only_for_an_override_chain() {
        let mut h = hierarchy(&[(1, 0), (2, 0)], &[(0, 10), (1, 11), (2, 12)]);
        assert!(is_union(&h, &[10, 11, 12]));
        h.add_member(id(3), "m", id(13), true);
        assert!(!is_union(&h, &[10, 11, 13]), "no common base");
        h.add_member(id(0), "x", id(20), false);
        h.add_member(id(1), "x", id(21), false);
        assert!(!is_union(&h, &[20, 21]), "attributes");
    }
}

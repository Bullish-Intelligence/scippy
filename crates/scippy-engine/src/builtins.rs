//! The classes that the language has built in, and their members.
//!
//! The pack declares them in a source file of the language. The engine reads that file with the
//! queries of the pack and keeps the names: each class, its bases, and its members.

use std::collections::HashMap;

use scippy_model::DeclKind;

use crate::facts::{FileFacts, ScopeId};

#[derive(Default)]
struct Class {
    bases: Vec<String>,
    members: HashMap<String, DeclKind>,
}

#[derive(Default)]
pub(crate) struct BuiltinClasses {
    classes: HashMap<String, Class>,
    /// The class that every class with no written base derives from.
    root: Option<String>,
}

impl BuiltinClasses {
    /// The classes that the top level of the file declares. `root` names the class that a class
    /// with no written base derives from.
    pub fn of(facts: &FileFacts, root: Option<String>) -> Self {
        let mut classes: HashMap<String, Class> = HashMap::new();
        for id in facts.def_ids() {
            let def = facts.def(id);
            if def.scope != ScopeId::ROOT || def.kind() != Some(DeclKind::Class) {
                continue;
            }
            let class = classes.entry(def.name.clone()).or_default();
            if let Some(written) = def.written() {
                let bases = written.bases.iter().filter_map(|b| facts.name_at(*b));
                class.bases = bases.map(str::to_owned).collect();
            }
            let Some(body) = facts.scope_of_extent(def.extent) else {
                continue;
            };
            for member in facts.def_ids().map(|m| facts.def(m)) {
                if let Some(kind) = member.kind().filter(|_| member.scope == body) {
                    class.members.insert(member.name.clone(), kind);
                }
            }
        }
        Self { classes, root }
    }

    /// The class that declares the member `name` of `class`, the first one in the method order,
    /// and what the member is.
    pub fn member<'a>(&'a self, class: &'a str, name: &str) -> Option<(&'a str, DeclKind)> {
        self.order(class)
            .into_iter()
            .find_map(|c| Some((c, *self.classes.get(c)?.members.get(name)?)))
    }

    /// The class and its bases. The file declares a consistent hierarchy, so the last place of
    /// each class in the depth-first walk gives the order.
    fn order<'a>(&'a self, class: &'a str) -> Vec<&'a str> {
        let mut walk = Vec::new();
        self.walk(class, &mut walk);
        let mut order: Vec<&str> = Vec::new();
        for &name in walk.iter().rev() {
            if !order.contains(&name) {
                order.push(name);
            }
        }
        order.reverse();
        order
    }

    fn walk<'a>(&'a self, class: &'a str, out: &mut Vec<&'a str>) {
        let Some(found) = self.classes.get(class) else {
            return;
        };
        out.push(class);
        for base in &found.bases {
            self.walk(base, out);
        }
        if let Some(root) = self.root.as_deref().filter(|r| *r != class)
            && found.bases.is_empty()
        {
            self.walk(root, out);
        }
    }
}

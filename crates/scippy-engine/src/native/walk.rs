//! The names that each built module holds.
//!
//! Every question about the code has its answer in the link: what a registered path names, which
//! type a block of methods extends, and which class a result type is.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::builds::Build;
use super::collect::{CodeExports, Item as Code, ItemKind, Mark, Register, Registration};
use super::table::{ExportTable, Wrapper};
use super::{Class, Form, Item, Member, Members, Native, Shape, Site};
use crate::facts::{ANY, Binding, Expr, TYPES};
use crate::inventory::FileId;
use crate::modules::Place;
use crate::outcome::{DefId, Outcome, Target};
use crate::resolver::Resolver;
use crate::span::Span;
use crate::typing::Atom;

/// An item of the exports of a file.
type Key = (FileId, usize);

/// The modules of these builds.
pub(crate) fn modules(resolver: &Resolver<'_>, builds: &[Build]) -> Vec<Native> {
    let Some(table) = resolver.inventory().pack().exports.as_ref() else {
        return Vec::new();
    };
    if builds.is_empty() {
        return Vec::new();
    }
    let project = Project::read(resolver, table);
    builds
        .iter()
        .filter_map(|build| project.module(build))
        .collect()
}

/// What the items of all files give together.
struct Project<'r, 'a> {
    resolver: &'r Resolver<'a>,
    table: &'a ExportTable,
    files: Vec<(FileId, &'a CodeExports)>,
    /// The item of each declaration, by the start of its name.
    named: HashMap<(FileId, u32), usize>,
    /// The blocks of methods of each class.
    blocks: HashMap<Key, Vec<Key>>,
    /// The classes that a macro can add to.
    generated: HashSet<Key>,
}

/// The classes of one module.
#[derive(Default)]
struct Classes {
    list: Vec<Class>,
    ids: HashMap<Key, usize>,
}

/// A function, the modules that its names hold, and whether only some builds call it.
type Visit = (Key, Vec<(String, usize)>, bool);

/// The modules that one registration walk fills.
#[derive(Default)]
struct Walk {
    modules: Vec<Members>,
    /// A module, the name under which it gets another one, and that one.
    children: Vec<(usize, String, usize, bool)>,
    seen: HashSet<Visit>,
}

impl<'r, 'a> Project<'r, 'a> {
    fn read(resolver: &'r Resolver<'a>, table: &'a ExportTable) -> Self {
        let files: Vec<(FileId, &'a CodeExports)> = resolver
            .inventory()
            .ids()
            .filter_map(|id| Some((id, resolver.file(id).exports()?)))
            .collect();
        let mut named = HashMap::new();
        for (file, exports) in &files {
            for (at, item) in exports.items.iter().enumerate() {
                if let Some(name) = item.name {
                    named.insert((*file, name.start), at);
                }
            }
        }
        let mut project = Self {
            resolver,
            table,
            files,
            named,
            blocks: HashMap::new(),
            generated: HashSet::new(),
        };
        project.attach();
        project
    }

    /// Find the class of each block of methods, and the classes that a macro names.
    fn attach(&mut self) {
        let mut blocks: HashMap<Key, Vec<Key>> = HashMap::new();
        let mut generated = HashSet::new();
        for &(file, exports) in &self.files {
            for (at, item) in exports.items.iter().enumerate() {
                if item.kind == ItemKind::Block && item.has(Mark::Methods) {
                    let class = item.ty.and_then(|ty| self.target(file, ty));
                    if let Some(class) = class {
                        blocks.entry(class).or_default().push((file, at));
                    }
                }
                if item.kind == ItemKind::Macro {
                    let facts = self.resolver.facts(file);
                    let first = facts
                        .refs
                        .partition_point(|r| r.span.start < item.span.start);
                    let inside = facts.refs[first..]
                        .iter()
                        .take_while(|r| r.span.start < item.span.end);
                    for reference in inside {
                        generated.extend(self.target(file, reference.span));
                    }
                }
            }
        }
        self.blocks = blocks;
        self.generated = generated;
    }

    fn exports(&self, file: FileId) -> Option<&'a CodeExports> {
        self.resolver.file(file).exports()
    }

    fn item(&self, (file, at): Key) -> Option<&'a Code> {
        self.exports(file)?.items.get(at)
    }

    fn text(&self, file: FileId, span: Span) -> &'a str {
        self.resolver.file(file).slice(span)
    }

    fn site(&self, file: FileId, name: Span) -> Site {
        Site {
            path: self.resolver.inventory().file(file).path().clone(),
            at: name.start,
        }
    }

    /// The one item of an entity.
    fn item_of(&self, outcome: &Outcome) -> Option<Key> {
        let Outcome::Resolved(Target::Entity(entity)) = outcome else {
            return None;
        };
        let [site] = entity.sites() else {
            return None;
        };
        self.item_of_def(*site)
    }

    fn item_of_def(&self, id: DefId) -> Option<Key> {
        let name = self.resolver.def(id).name_span;
        let at = *self.named.get(&(id.file(), name.start))?;
        Some((id.file(), at))
    }

    /// The item that the code at `span` names: the last name of its first argument.
    fn target(&self, file: FileId, span: Span) -> Option<Key> {
        let written = self.text(file, span);
        let first = written.split(',').next().unwrap_or(written);
        let end = first.trim_end_matches([')', '>', ' ', '\n']).len();
        let end = span.start + u32::try_from(end).ok()?;
        let facts = self.resolver.facts(file);
        let from = facts.refs.partition_point(|r| r.span.start < span.start);
        let found = facts.refs[from..]
            .iter()
            .position(|r| r.span.end == end)?;
        let reference = crate::facts::RefIndex(u32::try_from(from + found).ok()?);
        let answer = self.resolver.resolve_reference(file, reference);
        self.item_of(&answer.outcome)
    }

    /// A build decides whether the item or one around it is there.
    fn conditional(&self, (file, at): Key) -> bool {
        let mut next = Some(at);
        while let Some(at) = next {
            let Some(item) = self.item((file, at)) else {
                return false;
            };
            if item.has(Mark::Condition) {
                return true;
            }
            next = item.parent;
        }
        false
    }

    fn children(&self, (file, at): Key) -> impl Iterator<Item = (Key, &'a Code)> + use<'a> {
        let items = self.resolver.file(file).exports();
        let items = items.map_or(&[][..], |e| &e.items[..]);
        let all = items.iter().enumerate().skip(at + 1);
        all.filter(move |(_, item)| item.parent == Some(at))
            .map(move |(child, item)| ((file, child), item))
    }

    /// The name that the code gives an item: the one that an attribute writes, or its own one
    /// under the rule of `rename`.
    fn given_name(&self, (file, at): Key, rename: Option<&str>) -> Option<String> {
        let item = self.item((file, at))?;
        if item.has(Mark::Name) {
            let value = item.value(Mark::Name)?;
            return Some(self.table.plain_name(self.text(file, value)).to_owned());
        }
        let name = self.table.plain_name(self.text(file, item.name?));
        match rename {
            Some(rule) => recase(rule, name),
            None => Some(name.to_owned()),
        }
    }

    fn rename_rule(&self, (file, at): Key) -> Option<&'a str> {
        let value = self.item((file, at))?.value(Mark::RenameAll)?;
        Some(self.text(file, value))
    }

    fn module(&self, build: &Build) -> Option<Native> {
        let wanted = build.name.last()?;
        let packages = self.resolver.inventory().packages();
        let mut found = Vec::new();
        for &(file, exports) in &self.files {
            if packages.home_of(self.resolver.path_of(file)) != Some(build.krate.as_str()) {
                continue;
            }
            for (at, item) in exports.items.iter().enumerate() {
                if item.has(Mark::Module)
                    && matches!(item.kind, ItemKind::Function | ItemKind::Module)
                    && self.given_name((file, at), None).as_ref() == Some(wanted)
                {
                    found.push((file, at));
                }
            }
        }
        // Two functions of one name: a build takes one of them, and nothing says which one.
        let [root] = found[..] else {
            return None;
        };
        let mut classes = Classes::default();
        let members = self.module_members(root, &mut classes);
        let item = self.item(root)?;
        Some(Native {
            name: build.name.clone(),
            home: build.home.clone(),
            source: build.source.clone(),
            at: item.name.map(|name| self.site(root.0, name)),
            root: members,
            classes: classes.list,
        })
    }

    /// The names of the module that a function or a `mod` block makes.
    fn module_members(&self, key: Key, classes: &mut Classes) -> Members {
        let mut walk = Walk::default();
        walk.modules.push(Members::default());
        match self.item(key).map(|i| i.kind) {
            Some(ItemKind::Module) => self.block_module(key, &mut walk, classes),
            Some(ItemKind::Function) => {
                let env = self.params(key).into_iter().flatten();
                let env = env.map(|(_, name)| (name, 0)).collect();
                self.run(key, env, false, &mut walk, classes);
            }
            _ => walk.modules[0].open = true,
        }
        assemble(&walk, 0, &mut HashSet::new())
    }

    /// The parameters of a function that hold a module, each with its position.
    fn params(&self, (file, at): Key) -> Option<Vec<(usize, String)>> {
        let item = self.item((file, at))?;
        let facts = self.resolver.facts(file);
        let scope = facts.scope_of_extent(item.span)?;
        let all = facts.index.parameters.get(&scope)?;
        let held = &self.exports(file)?.params;
        let modules = all.iter().enumerate().filter_map(|(position, local)| {
            let def = facts.def(*local);
            let holds = held.contains(&def.name_span);
            holds.then(|| (position, def.name.clone()))
        });
        Some(modules.collect())
    }

    /// A `mod` block: its marked items, its exports, and the body of its init function.
    fn block_module(&self, key: Key, walk: &mut Walk, classes: &mut Classes) {
        let (file, _) = key;
        for (child, item) in self.children(key) {
            let export = item.has(Mark::Export);
            match item.kind {
                ItemKind::Use if export => self.exported_use(child, walk, classes),
                ItemKind::Function if item.has(Mark::Init) => {
                    let env = self.params(child).into_iter().flatten();
                    let env = env.map(|(_, name)| (name, 0)).collect();
                    let conditional = self.conditional(child);
                    self.run(child, env, conditional, walk, classes);
                }
                ItemKind::Class | ItemKind::Enum if item.has(Mark::Class) => {
                    self.put(0, child, None, false, walk, classes);
                }
                ItemKind::Function if item.has(Mark::Function) => {
                    self.put(0, child, None, false, walk, classes);
                }
                ItemKind::Module if item.has(Mark::Module) => {
                    self.put(0, child, None, false, walk, classes);
                }
                ItemKind::Value if export => self.put(0, child, None, false, walk, classes),
                ItemKind::Macro => walk.modules[0].open = true,
                _ => {}
            }
        }
        let globs = &self.resolver.facts(file).globs;
        let spans = self.children(key).filter(|(_, i)| i.kind == ItemKind::Use);
        for (_, item) in spans {
            if item.has(Mark::Export) && globs.iter().any(|g| item.span.contains(g.whole)) {
                walk.modules[0].open = true;
            }
        }
    }

    fn exported_use(&self, key: Key, walk: &mut Walk, classes: &mut Classes) {
        let (file, _) = key;
        let Some(item) = self.item(key) else {
            return;
        };
        let conditional = self.conditional(key);
        let facts = self.resolver.facts(file);
        for local in facts.def_ids() {
            let def = facts.def(local);
            if !matches!(def.binding, Binding::Imported(_)) || !item.span.contains(def.name_span) {
                continue;
            }
            let id = Resolver::id(file, local);
            self.resolver.begin_reference();
            let target = self.item_of(&self.resolver.follow_item(id, ANY));
            match target {
                Some(target) => {
                    // A class, a function, and a module keep the name that they give
                    // themselves, also under `use .. as ..`. A value has the name of the `use`.
                    let value = self.item(target).is_some_and(|i| i.kind == ItemKind::Value);
                    let name = value.then_some(def.name.as_str());
                    self.put(0, target, name, conditional, walk, classes);
                }
                None => walk.modules[0].hide_name(def.name.clone(), conditional),
            }
        }
    }

    /// Give the module at `to` the item at `key`, under `name` or the name of the item.
    fn put(
        &self,
        to: usize,
        key: Key,
        name: Option<&str>,
        optional: bool,
        walk: &mut Walk,
        classes: &mut Classes,
    ) {
        match self.exported(key, classes) {
            Some((own, mut member)) => {
                member.optional |= optional;
                let name = name.map_or(own, str::to_owned);
                walk.modules[to].add(name, member);
            }
            None => match name {
                Some(name) => walk.modules[to].hide_name(name.to_owned(), optional),
                None => walk.modules[to].open = true,
            },
        }
    }

    /// The name and the member that an item is in a module. `None` when the item is nothing that
    /// a module can hold.
    fn exported(&self, key: Key, classes: &mut Classes) -> Option<(String, Member)> {
        let (file, _) = key;
        let item = self.item(key)?;
        let name = self.given_name(key, None)?;
        let at = item.name.map(|n| self.site(file, n));
        let found = match item.kind {
            ItemKind::Class | ItemKind::Enum if item.has(Mark::Class) => {
                Item::Class(self.class(key, classes))
            }
            ItemKind::Exception => Item::Class(self.class(key, classes)),
            ItemKind::Function if item.has(Mark::Function) => Item::Function {
                form: Form::Plain,
                result: self.result(key, classes),
            },
            ItemKind::Module if item.has(Mark::Module) => {
                Item::Module(self.module_members(key, classes))
            }
            ItemKind::Value => Item::Value(None),
            _ => return None,
        };
        let member = Member {
            at,
            item: found,
            optional: self.conditional(key),
        };
        Some((name, member))
    }

    /// Follow the registrations of a function. `env` says which module each of its names holds.
    fn run(
        &self,
        key: Key,
        mut env: BTreeMap<String, usize>,
        conditional: bool,
        walk: &mut Walk,
        classes: &mut Classes,
    ) {
        let (file, _) = key;
        let (Some(item), Some(exports)) = (self.item(key), self.exports(file)) else {
            return;
        };
        let held: Vec<(String, usize)> = env.iter().map(|(n, m)| (n.clone(), *m)).collect();
        if !walk.seen.insert((key, held, conditional)) {
            return;
        }
        let body = item.span;
        let conditional = conditional || self.conditional(key);
        let in_branch = |span: Span| {
            let mut branches = exports.branches.iter();
            branches.any(|b| body.contains(*b) && b.contains(span))
        };
        let in_some_builds = |span: Span| {
            let statement = exports.items.iter().any(|i| {
                i.kind == ItemKind::Statement
                    && i.has(Mark::Condition)
                    && body.contains(i.span)
                    && i.span.contains(span)
            });
            conditional || statement
        };

        enum Event<'e> {
            Made(Span),
            Register(&'e Register),
            Call(&'e super::collect::Call),
        }
        let mut events: Vec<(Span, Event<'_>)> = Vec::new();
        let made = exports.made.iter().filter(|(name, _)| body.contains(*name));
        events.extend(made.map(|(name, text)| (*name, Event::Made(*text))));
        let registers = exports.registers.iter();
        let registers = registers.filter(|(at, _)| body.contains(**at));
        events.extend(registers.map(|(at, r)| (*at, Event::Register(r))));
        let calls = exports.calls.iter().filter(|(at, _)| {
            body.contains(**at) && !exports.registers.keys().any(|r| r.contains(**at))
        });
        events.extend(calls.map(|(at, c)| (*at, Event::Call(c))));
        events.sort_by_key(|(at, _)| at.start);

        let mut made_names: HashMap<usize, String> = HashMap::new();
        for (at, event) in events {
            match event {
                Event::Made(text) => {
                    let module = walk.modules.len();
                    walk.modules.push(Members::default());
                    env.insert(self.text(file, at).to_owned(), module);
                    made_names.insert(module, self.text(file, text).to_owned());
                }
                Event::Register(register) => {
                    let Some(&to) = env.get(self.text(file, register.on)) else {
                        continue;
                    };
                    let name = register.text.map(|t| self.text(file, t).to_owned());
                    let (sometimes, optional) = (in_branch(at), in_some_builds(at));
                    match register.kind {
                        Registration::Item => {
                            let target = register.target.and_then(|t| self.target(file, t));
                            match target {
                                Some(target) if !sometimes => {
                                    let name = name.as_deref();
                                    self.put(to, target, name, optional, walk, classes);
                                }
                                _ => {
                                    let own = target.and_then(|t| self.given_name(t, None));
                                    match name.or(own) {
                                        Some(name) => walk.modules[to].hide_name(name, optional),
                                        None => walk.modules[to].open = true,
                                    }
                                }
                            }
                        }
                        Registration::Submodule => {
                            let child = register.target.map(|t| self.text(file, t));
                            let child = child.and_then(|c| env.get(c).copied());
                            match child.and_then(|c| Some((c, made_names.get(&c)?.clone()))) {
                                Some((_, name)) if sometimes => {
                                    walk.modules[to].hide_name(name, optional);
                                }
                                Some((child, name)) => {
                                    walk.children.push((to, name, child, optional));
                                }
                                None => walk.modules[to].open = true,
                            }
                        }
                        Registration::Unknown => match name {
                            Some(name) => walk.modules[to].hide_name(name, optional),
                            None => walk.modules[to].open = true,
                        },
                    }
                }
                Event::Call(call) => {
                    let passed: Vec<(usize, usize)> = call
                        .args
                        .iter()
                        .enumerate()
                        .filter_map(|(position, arg)| {
                            let arg = self.unwrapped(file, *arg);
                            Some((position, *env.get(self.text(file, arg))?))
                        })
                        .collect();
                    if passed.is_empty() {
                        continue;
                    }
                    let callee = call.callee.and_then(|c| self.target(file, c));
                    let callee = callee.filter(|c| {
                        self.item(*c)
                            .is_some_and(|i| i.kind == ItemKind::Function)
                    });
                    let params = callee.and_then(|c| self.params(c));
                    let mut inner = BTreeMap::new();
                    for (position, module) in passed {
                        let param = params
                            .iter()
                            .flatten()
                            .find(|(at, _)| *at == position);
                        match param {
                            Some((_, name)) => {
                                inner.insert(name.clone(), module);
                            }
                            None => walk.modules[module].open = true,
                        }
                    }
                    if let Some(callee) = callee {
                        let optional = in_some_builds(at);
                        // What a branch registers is not certain.
                        if in_branch(at) {
                            for module in inner.values() {
                                walk.modules[*module].open = true;
                            }
                        } else {
                            self.run(callee, inner, optional, walk, classes);
                        }
                    }
                }
            }
        }
    }

    /// The code under the references and the parentheses.
    fn unwrapped(&self, file: FileId, mut span: Span) -> Span {
        while let Some(Expr::Wrap { head }) = self.resolver.facts(file).exprs.get(&span) {
            span = *head;
        }
        span
    }

    fn class(&self, key: Key, classes: &mut Classes) -> usize {
        if let Some(&id) = classes.ids.get(&key) {
            return id;
        }
        let id = classes.list.len();
        classes.ids.insert(key, id);
        let (file, _) = key;
        let item = self.item(key);
        classes.list.push(Class {
            name: self.given_name(key, None).unwrap_or_default(),
            at: item.and_then(|i| i.name).map(|n| self.site(file, n)),
            bases: Vec::new(),
            constructor: None,
            members: Members::default(),
        });
        let Some(item) = item else {
            return id;
        };
        let mut members = Members {
            // A macro declares the class, or adds to it.
            open: item.kind == ItemKind::Exception || self.generated.contains(&key),
            ..Members::default()
        };
        if item.has(Mark::Extends) {
            match self.base(key, item) {
                Some(base) => {
                    let base = self.class(base, classes);
                    classes.list[id].bases.push(base);
                }
                None => members.open = true,
            }
        }
        self.fields(key, id, &mut members, classes);
        let mut constructor = None;
        for &block in self.blocks.get(&key).into_iter().flatten() {
            self.block(block, &mut members, &mut constructor, classes);
        }
        classes.list[id].members = members;
        classes.list[id].constructor = constructor;
        id
    }

    fn base(&self, key: Key, item: &Code) -> Option<Key> {
        let (file, _) = key;
        let name = self.text(file, item.value(Mark::Extends)?);
        self.resolver.begin_reference();
        let found = self
            .resolver
            .path(file, item.span.start, &[name], TYPES, None);
        let base = self.item_of(&found)?;
        let class = self.item(base)?;
        let is_class = class.has(Mark::Class) || class.kind == ItemKind::Exception;
        (is_class && base != key).then_some(base)
    }

    /// The fields with a getter or a setter, and the variants of an enum.
    fn fields(&self, key: Key, id: usize, members: &mut Members, classes: &mut Classes) {
        let (file, _) = key;
        let all = self.item(key).is_some_and(|i| i.has(Mark::AccessAll));
        let rename = self.rename_rule(key);
        for (child, item) in self.children(key) {
            let shape = match item.kind {
                ItemKind::Field if all || item.has(Mark::Access) => {
                    let def = item.name.and_then(|n| self.def_at(file, n));
                    let ty = def.and_then(|d| self.resolver.def(d).written()?.ty);
                    ty.and_then(|ty| self.shape(file, ty, classes))
                }
                // A variant that holds no data is an instance of the enum.
                ItemKind::Variant => (!item.has_body).then_some(Shape::Class(id)),
                _ => continue,
            };
            let Some(name) = self.given_name(child, rename) else {
                members.open = true;
                continue;
            };
            let member = Member {
                at: item.name.map(|n| self.site(file, n)),
                item: Item::Value(shape),
                optional: self.conditional(child),
            };
            members.add(name, member);
        }
    }

    /// The methods of one block.
    fn block(
        &self,
        block: Key,
        members: &mut Members,
        constructor: &mut Option<Member>,
        classes: &mut Classes,
    ) {
        let (file, _) = block;
        let rename = self.rename_rule(block);
        // The names of the properties that only a setter has given so far.
        let mut set_only = HashSet::new();
        for (key, item) in self.children(block) {
            match item.kind {
                ItemKind::Function => {}
                ItemKind::Value if item.has(Mark::ClassValue) => {}
                ItemKind::Macro => {
                    members.open = true;
                    continue;
                }
                _ => continue,
            }
            let (getter, setter) = (item.has(Mark::Getter), item.has(Mark::Setter));
            let mut name = self.given_name(key, rename);
            if (getter || setter) && item.value(Mark::Name).is_none() {
                let prefix = match getter {
                    true => &self.table.getter_prefix,
                    false => &self.table.setter_prefix,
                };
                let cut = prefix.as_deref().zip(name.as_deref());
                if let Some(rest) = cut.and_then(|(p, n)| n.strip_prefix(p)) {
                    name = Some(rest.to_owned());
                }
            }
            let Some(name) = name else {
                members.open = true;
                continue;
            };
            let at = item.name.map(|n| self.site(file, n));
            // A block under a condition is a condition of each of its methods.
            let optional = self.conditional(key);
            if item.has(Mark::New) {
                let form = Form::Method;
                let item = Item::Function { form, result: None };
                let one = Member { at, item, optional };
                // Two constructors: neither one is certain.
                let second = constructor.replace(one).is_some();
                if let Some(held) = constructor.as_mut().filter(|_| second) {
                    held.at = None;
                }
                continue;
            }
            let found = if item.has(Mark::ClassValue) {
                Item::Value(self.result(key, classes))
            } else {
                let form = match () {
                    () if getter || setter => Form::Property,
                    () if item.has(Mark::Static) => Form::Static,
                    () if item.has(Mark::ClassMethod) => Form::Class,
                    () => Form::Method,
                };
                // A setter gives no value.
                let result = match setter {
                    true => None,
                    false => self.result(key, classes),
                };
                Item::Function { form, result }
            };
            // A getter and a setter are one property, and the getter stands for it.
            let property = matches!(
                members.names.get(&name).map(|m| &m.item),
                Some(Item::Function {
                    form: Form::Property,
                    ..
                })
            );
            if property && setter {
                continue;
            }
            let member = Member {
                at,
                item: found,
                optional,
            };
            if property && getter && set_only.remove(&name) {
                members.names.insert(name, member);
                continue;
            }
            if setter {
                set_only.insert(name.clone());
            }
            members.add(name, member);
        }
    }

    fn def_at(&self, file: FileId, name: Span) -> Option<DefId> {
        let local = *self.resolver.facts(file).index.def_at.get(&name)?;
        Some(Resolver::id(file, local))
    }

    /// The class that a call of the function at `key` gives.
    fn result(&self, key: Key, classes: &mut Classes) -> Option<Shape> {
        let (file, _) = key;
        let def = self.def_at(file, self.item(key)?.name?)?;
        let returns = self.resolver.def(def).written()?.returns?;
        self.shape(file, returns, classes)
    }

    /// A written type, without the wrappers that the binding takes off. A wrapper is known by
    /// its last name, because a glob import can bring it from outside the project.
    fn shape(&self, file: FileId, span: Span, classes: &mut Classes) -> Option<Shape> {
        match self.resolver.facts(file).exprs.get(&span) {
            Some(Expr::Wrap { head }) => return self.shape(file, *head, classes),
            Some(Expr::Tuple(args)) => {
                let all = args.iter().map(|a| self.shape(file, *a, classes));
                return all.collect::<Option<Vec<_>>>().map(Shape::Tuple);
            }
            Some(Expr::Index { head, args }) => {
                self.resolver.begin_reference();
                let own = matches!(self.resolver.place_at(file, *head), Place::Type(_));
                let name = self.text(file, *head);
                let name = name.rsplit(':').next().unwrap_or(name);
                let wrapper = self.table.wrappers.get(name).filter(|_| !own);
                if let Some(&wrapper) = wrapper {
                    let inner = self.shape(file, *args.first()?, classes)?;
                    return Some(wrapped(wrapper, inner));
                }
            }
            _ => {}
        }
        self.resolver.begin_reference();
        let ty = self.resolver.ty_of_annotation(file, span, None);
        self.shape_of(&ty, classes)
    }

    fn shape_of(&self, ty: &[Atom], classes: &mut Classes) -> Option<Shape> {
        match ty {
            [Atom::Inst(class, _)] => {
                let key = self.item_of_def(*class)?;
                let item = self.item(key)?;
                let is_class = item.has(Mark::Class) || item.kind == ItemKind::Exception;
                is_class.then(|| Shape::Class(self.class(key, classes)))
            }
            [Atom::Ext(path, args)] => {
                let name = path.rsplit(':').next().unwrap_or(path);
                let wrapper = *self.table.wrappers.get(name)?;
                let inner = self.shape_of(args.first()?, classes)?;
                Some(wrapped(wrapper, inner))
            }
            _ => None,
        }
    }
}

fn wrapped(wrapper: Wrapper, inner: Shape) -> Shape {
    match wrapper {
        Wrapper::Value => inner,
        Wrapper::Optional => Shape::Optional(Box::new(inner)),
        Wrapper::List => Shape::List(Box::new(inner)),
    }
}

/// A module with the modules that it got.
fn assemble(walk: &Walk, at: usize, above: &mut HashSet<usize>) -> Members {
    let mut members = walk.modules[at].clone();
    above.insert(at);
    for (parent, name, child, optional) in &walk.children {
        if *parent == at && !above.contains(child) {
            let item = Item::Module(assemble(walk, *child, above));
            let member = Member {
                at: None,
                item,
                optional: *optional,
            };
            members.add(name.clone(), member);
        }
    }
    above.remove(&at);
    members
}

/// A name under a rule of `rename_all`. `None` for a rule that is not known.
fn recase(rule: &str, name: &str) -> Option<String> {
    let mut words: Vec<String> = Vec::new();
    for part in name.split('_').filter(|p| !p.is_empty()) {
        let mut word = String::new();
        let mut small = false;
        for c in part.chars() {
            if c.is_uppercase() && small {
                words.push(std::mem::take(&mut word));
            }
            small = !c.is_uppercase();
            word.extend(c.to_lowercase());
        }
        words.push(word);
    }
    let capital = |word: &String| {
        let mut chars = word.chars();
        let first = chars.next().into_iter().flat_map(char::to_uppercase);
        first.chain(chars).collect::<String>()
    };
    Some(match rule {
        "snake_case" => words.join("_"),
        "SCREAMING_SNAKE_CASE" => words.join("_").to_uppercase(),
        "kebab-case" => words.join("-"),
        "SCREAMING-KEBAB-CASE" => words.join("-").to_uppercase(),
        "lowercase" => name.to_lowercase(),
        "UPPERCASE" => name.to_uppercase(),
        "PascalCase" => words.iter().map(capital).collect(),
        "camelCase" => {
            let rest = words.iter().skip(1).map(capital);
            words.first().cloned().into_iter().chain(rest).collect()
        }
        _ => return None,
    })
}

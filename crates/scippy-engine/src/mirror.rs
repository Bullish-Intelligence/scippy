//! A native module, written in the language of a pack that imports it.
//!
//! The text is a source file that no disk holds. The pack reads it like any other file, so an
//! import, a constructor, a base class, and a result type need no rule of their own. Each
//! declaration of the text stands for the declaration of the native code that [`Mirror::names`]
//! gives. A declaration with none hides every other declaration of its name.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use scippy_model::ProjectRelativePath;
use serde::Deserialize;

use crate::native::{Class, Form, Item, Member, Members, Native, Shape, Site};
use crate::pack::Pack;

/// The `[mirror]` table of a pack: how each kind of member is written. A template holds the
/// places `{name}`, `{bases}`, `{result}`, `{type}`, `{module}`, `{alias}`, `{other}`, and `{0}`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MirrorTable {
    class: String,
    function: String,
    method: String,
    r#static: String,
    class_method: String,
    property: String,
    constructor: String,
    result: String,
    value: String,
    typed: String,
    import: String,
    alias: String,
    empty: String,
    indent: String,
    optional: String,
    list: String,
    tuple: String,
    open_base: String,
    reserved: Vec<String>,
}

/// One file that no disk holds.
#[derive(Clone, Debug)]
pub struct Mirror {
    pub path: ProjectRelativePath,
    pub text: String,
    /// The declaration of the module.
    pub at: Option<Site>,
    /// The declaration that stands behind each declaration of the text, by the start of its
    /// name.
    pub names: Vec<(u32, Option<Site>)>,
    /// The starts of the names that only some builds have.
    pub optional: Vec<u32>,
    /// The module can have more names than the text declares.
    pub open: bool,
}

impl Pack {
    /// The mirrors of these modules, beside the source files at `files`. A module that a source
    /// file of the project already is gets none, and so does one whose package is no folder of
    /// the project, or several.
    pub fn mirrors(&self, natives: &[Native], files: &[ProjectRelativePath]) -> Vec<Mirror> {
        let (Some(table), Some(paths)) = (&self.mirror, &self.paths) else {
            return Vec::new();
        };
        let (Some(module_file), Some(package_file)) =
            (paths.templates.first(), paths.package_file.as_deref())
        else {
            return Vec::new();
        };
        let files: BTreeSet<&str> = files.iter().map(ProjectRelativePath::as_str).collect();
        let package = |dir: &str| files.contains(join(dir, package_file).as_str());
        let mut out = Vec::new();
        for native in natives {
            let Some(base) = base_of(native, package_file, &files) else {
                continue;
            };
            let path = join(&base, &native.name.join("/"));
            if files.contains(module_file.fill(&path).as_str()) || package(&path) {
                continue;
            }
            Writer::new(table, native).write(
                &path,
                &|path, is_package| match is_package {
                    true => join(path, package_file),
                    false => module_file.fill(path),
                },
                &mut out,
            );
        }
        out
    }
}

fn join(dir: &str, rest: &str) -> String {
    crate::roots::join(dir, rest)
}

/// The folder that the name of a module starts from.
fn base_of(native: &Native, package_file: &str, files: &BTreeSet<&str>) -> Option<String> {
    let first = native.source.as_ref().unwrap_or(&native.home);
    let (_, above) = native.name.split_last()?;
    if above.is_empty() {
        return Some(first.clone());
    }
    let file = join(&above.join("/"), package_file);
    if files.contains(join(first, &file).as_str()) {
        return Some(first.clone());
    }
    let below = files
        .iter()
        .filter(|path| crate::roots::strip_dir(path, &native.home).is_some())
        .filter_map(|path| {
            let base = path.strip_suffix(file.as_str())?;
            match base.is_empty() {
                true => Some(""),
                false => base.strip_suffix('/'),
            }
        });
    let mut found: BTreeSet<&str> = below.collect();
    match (found.pop_first(), found.is_empty()) {
        (Some(base), true) => Some(base.to_owned()),
        _ => None,
    }
}

/// One module of a native module: its dotted parts and its names.
struct Module<'n> {
    parts: Vec<String>,
    members: &'n Members,
    at: Option<&'n Site>,
}

struct Writer<'n> {
    table: &'n MirrorTable,
    native: &'n Native,
    modules: Vec<Module<'n>>,
    /// The module that declares each class, and the name that it has there.
    homes: HashMap<usize, (usize, String)>,
}

/// The text of one module while it grows.
#[derive(Default)]
struct Text {
    body: String,
    names: Vec<(usize, Option<Site>)>,
    optional: Vec<usize>,
    /// The classes of other modules that the text names, by the alias of each.
    imports: BTreeMap<String, usize>,
    written: HashSet<usize>,
}

impl<'n> Writer<'n> {
    fn new(table: &'n MirrorTable, native: &'n Native) -> Self {
        let mut writer = Self {
            table,
            native,
            modules: Vec::new(),
            homes: HashMap::new(),
        };
        writer.add(native.name.clone(), &native.root, native.at.as_ref());
        for (at, module) in writer.modules.iter().enumerate() {
            for (name, member) in &module.members.names {
                if let Item::Class(class) = member.item
                    && writer.named(name)
                {
                    let home = writer.homes.entry(class);
                    home.or_insert_with(|| (at, name.clone()));
                }
            }
        }
        writer
    }

    fn add(&mut self, parts: Vec<String>, members: &'n Members, at: Option<&'n Site>) {
        let module = Module {
            parts: parts.clone(),
            members,
            at,
        };
        self.modules.push(module);
        for (name, member) in &members.names {
            if let Item::Module(inner) = &member.item
                && self.named(name)
            {
                let mut parts = parts.clone();
                parts.push(name.clone());
                self.add(parts, inner, member.at.as_ref());
            }
        }
    }

    /// The name can stand in a declaration.
    fn named(&self, name: &str) -> bool {
        let mut chars = name.chars();
        chars.next().is_some_and(|c| c.is_alphabetic() || c == '_')
            && chars.all(|c| c.is_alphanumeric() || c == '_')
            && !self.table.reserved.iter().any(|r| r == name)
    }

    fn write(&self, base: &str, file: &dyn Fn(&str, bool) -> String, out: &mut Vec<Mirror>) {
        let root = self.native.name.len();
        for (at, module) in self.modules.iter().enumerate() {
            let package = self.modules.iter().any(|other| {
                other.parts.len() > module.parts.len() && other.parts.starts_with(&module.parts)
            });
            let mut path = base.to_owned();
            for part in &module.parts[root..] {
                path = join(&path, part);
            }
            let Ok(path) = ProjectRelativePath::new(&file(&path, package)) else {
                continue;
            };
            let mut text = Text::default();
            self.module(at, &mut text);
            let mut head = String::new();
            for (alias, class) in &text.imports {
                let Some((home, name)) = self.homes.get(class) else {
                    continue;
                };
                let from = self.modules[*home].parts.join(".");
                let import = &self.table.import;
                let import = import.replace("{module}", &from).replace("{name}", name);
                line(&mut head, &import.replace("{alias}", alias));
            }
            let place = |at: usize| u32::try_from(head.len() + at).ok();
            let names = text.names.into_iter();
            let names = names.filter_map(|(at, site)| Some((place(at)?, site)));
            out.push(Mirror {
                path,
                names: names.collect(),
                optional: text.optional.into_iter().filter_map(place).collect(),
                open: module.members.open,
                at: module.at.cloned(),
                text: head + &text.body,
            });
        }
    }

    fn module(&self, at: usize, text: &mut Text) {
        let module = &self.modules[at];
        let taken: HashSet<&str> = module.members.names.keys().map(String::as_str).collect();
        for (name, member) in &module.members.names {
            if !self.named(name) {
                continue;
            }
            match &member.item {
                Item::Class(class) => {
                    self.class_name(at, *class, name, member.optional, &taken, text);
                }
                Item::Module(_) => {
                    let from = module.parts.join(".");
                    self.import(&from, name, name, member.optional, text);
                }
                _ => self.member(at, None, name, member, &taken, "", text),
            }
        }
    }

    /// Write the line that imports `name` of the module `from` as `alias`.
    fn import(&self, from: &str, name: &str, alias: &str, optional: bool, text: &mut Text) {
        let import = &self.table.import;
        let import = import.replace("{module}", from).replace("{name}", name);
        push(text, "", &import, "{alias}", alias, None, optional);
    }

    /// The class under `name` in the module at `at`: its declaration, or its other name.
    fn class_name(
        &self,
        at: usize,
        class: usize,
        name: &str,
        optional: bool,
        taken: &HashSet<&str>,
        text: &mut Text,
    ) {
        let Some((home, own)) = self.homes.get(&class) else {
            return;
        };
        if *home == at && own == name {
            self.class(at, class, taken, text);
        } else if *home == at {
            self.class(at, class, taken, text);
            let alias = self.table.alias.replace("{other}", own);
            let site = self.native.classes[class].at.clone();
            push(text, "", &alias, "{name}", name, site, optional);
        } else {
            let from = self.modules[*home].parts.join(".");
            self.import(&from, own, name, optional, text);
        }
    }

    /// Declare a class in its module, after its bases.
    fn class(&self, at: usize, id: usize, taken: &HashSet<&str>, text: &mut Text) {
        if !text.written.insert(id) {
            return;
        }
        let Some((_, name)) = self.homes.get(&id) else {
            return;
        };
        let class: &Class = &self.native.classes[id];
        let mut open = class.members.open;
        let mut bases = Vec::new();
        for &base in &class.bases {
            match self.homes.get(&base) {
                Some((home, _)) if *home == at => self.class(at, base, taken, text),
                Some(_) => {}
                None => open = true,
            }
            bases.extend(self.type_name(at, base, taken, text));
        }
        // A base that is not known comes first: it can have any name before the others.
        if open {
            bases.insert(0, self.table.open_base.clone());
        }
        let head = self.table.class.replace("{bases}", &bases.join(", "));
        let head = head.replace("()", "");
        let optional = self.optional(id);
        push(text, "", &head, "{name}", name, class.at.clone(), optional);
        let indent = self.table.indent.as_str();
        // A member can have the name of a type, and would stand for it in the body.
        let mut inside: HashSet<&str> = class.members.names.keys().map(String::as_str).collect();
        inside.retain(|n| self.named(n));
        let start = text.body.len();
        if let Some(constructor) = &class.constructor {
            let template = self.table.method.replace("{result}", "");
            let name = &self.table.constructor;
            let (at, optional) = (constructor.at.clone(), constructor.optional);
            push(text, indent, &template, "{name}", name, at, optional);
        }
        for (name, member) in &class.members.names {
            if self.named(name) {
                self.member(at, Some(id), name, member, &inside, indent, text);
            }
        }
        if text.body.len() == start {
            text.body.push_str(indent);
            line(&mut text.body, &self.table.empty);
        }
    }

    /// A function or a value, of a module or of the class `of`.
    #[allow(clippy::too_many_arguments)]
    fn member(
        &self,
        at: usize,
        of: Option<usize>,
        name: &str,
        member: &Member,
        taken: &HashSet<&str>,
        indent: &str,
        text: &mut Text,
    ) {
        let table = self.table;
        let template = match &member.item {
            Item::Function { form, result } => {
                let template = match (form, of) {
                    (Form::Plain, _) => &table.function,
                    (Form::Method, _) => &table.method,
                    (Form::Static, _) => &table.r#static,
                    (Form::Class, _) => &table.class_method,
                    (Form::Property, _) => &table.property,
                };
                let result = result
                    .as_ref()
                    .and_then(|shape| self.shape(at, shape, taken, text))
                    .map(|ty| table.result.replace("{type}", &ty));
                template.replace("{result}", result.as_deref().unwrap_or(""))
            }
            Item::Value(shape) => {
                let ty = shape
                    .as_ref()
                    .and_then(|shape| self.shape(at, shape, taken, text));
                match ty {
                    Some(ty) => table.typed.replace("{type}", &ty),
                    None => table.value.clone(),
                }
            }
            Item::Opaque | Item::Module(_) | Item::Class(_) => table.value.clone(),
        };
        let (at, optional) = (member.at.clone(), member.optional);
        push(text, indent, &template, "{name}", name, at, optional);
    }

    /// The class is optional under the name that it is declared with.
    fn optional(&self, class: usize) -> bool {
        let Some((home, name)) = self.homes.get(&class) else {
            return false;
        };
        let member = self.modules[*home].members.names.get(name);
        member.is_some_and(|m| m.optional)
    }

    /// The text that names a class in the module at `at`.
    fn type_name(
        &self,
        at: usize,
        class: usize,
        taken: &HashSet<&str>,
        text: &mut Text,
    ) -> Option<String> {
        let (home, name) = self.homes.get(&class)?;
        if *home == at && !taken.contains(name.as_str()) {
            return Some(name.clone());
        }
        let alias = format!("_mirror{class}");
        text.imports.insert(alias.clone(), class);
        Some(alias)
    }

    fn shape(
        &self,
        at: usize,
        shape: &Shape,
        taken: &HashSet<&str>,
        text: &mut Text,
    ) -> Option<String> {
        let table = self.table;
        Some(match shape {
            Shape::Class(class) => self.type_name(at, *class, taken, text)?,
            Shape::Optional(inner) => {
                let inner = self.shape(at, inner, taken, text)?;
                table.optional.replace("{0}", &inner)
            }
            Shape::List(_) | Shape::Tuple(_) if hidden_form(table, shape, taken) => return None,
            Shape::List(inner) => {
                let inner = self.shape(at, inner, taken, text)?;
                table.list.replace("{0}", &inner)
            }
            Shape::Tuple(parts) => {
                let parts = parts.iter().map(|p| self.shape(at, p, taken, text));
                let parts = parts.collect::<Option<Vec<_>>>()?;
                table.tuple.replace("{0}", &parts.join(", "))
            }
        })
    }
}

/// A member has the name that the form of the type starts with.
fn hidden_form(table: &MirrorTable, shape: &Shape, taken: &HashSet<&str>) -> bool {
    let form = match shape {
        Shape::List(_) => &table.list,
        _ => &table.tuple,
    };
    let head = form.split('[').next().unwrap_or(form);
    taken.contains(head)
}

fn line(into: &mut String, text: &str) {
    into.push_str(text);
    into.push('\n');
}

/// Write a template whose place `mark` is a name that stands for `site`.
fn push(
    text: &mut Text,
    indent: &str,
    template: &str,
    mark: &str,
    name: &str,
    site: Option<Site>,
    optional: bool,
) {
    for (number, part) in template.split('\n').enumerate() {
        if number > 0 {
            text.body.push('\n');
        }
        text.body.push_str(indent);
        match part.split_once(mark) {
            Some((before, after)) => {
                text.body.push_str(before);
                text.names.push((text.body.len(), site.clone()));
                if optional {
                    text.optional.push(text.body.len());
                }
                text.body.push_str(name);
                text.body.push_str(after);
            }
            None => text.body.push_str(part),
        }
    }
    text.body.push('\n');
}

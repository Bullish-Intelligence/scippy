//! What the export query of a pack says about one file.

use std::collections::{BTreeMap, HashMap};

use super::table::ExportTable;
use crate::span::Span;
use crate::syntax::{Presence, Query, Tree};

/// What an attribute says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mark {
    Class,
    Methods,
    Function,
    Module,
    New,
    Getter,
    Setter,
    Static,
    ClassMethod,
    ClassValue,
    Export,
    Init,
    Condition,
    Name,
    RenameAll,
    Extends,
    Access,
    AccessAll,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ItemKind {
    Class,
    Enum,
    Function,
    Module,
    /// A block of methods of a type.
    Block,
    Field,
    Variant,
    Value,
    Use,
    Statement,
    /// A macro that declares a class: its name, and the text of its base.
    Exception,
    Macro,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Registration {
    Item,
    Submodule,
    /// A way of registration that the query does not read.
    Unknown,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum NativeRule {
    Mark(Mark),
    Item(ItemKind),
    Register(Registration),
    Call,
    Param,
    Made,
    Branch,
}

const MARKS: [(&str, Mark); 18] = [
    ("class", Mark::Class),
    ("methods", Mark::Methods),
    ("function", Mark::Function),
    ("module", Mark::Module),
    ("new", Mark::New),
    ("getter", Mark::Getter),
    ("setter", Mark::Setter),
    ("static", Mark::Static),
    ("class-method", Mark::ClassMethod),
    ("class-value", Mark::ClassValue),
    ("export", Mark::Export),
    ("init", Mark::Init),
    ("condition", Mark::Condition),
    ("name", Mark::Name),
    ("rename-all", Mark::RenameAll),
    ("extends", Mark::Extends),
    ("access", Mark::Access),
    ("access-all", Mark::AccessAll),
];

const ITEMS: [(&str, ItemKind); 12] = [
    ("class", ItemKind::Class),
    ("enum", ItemKind::Enum),
    ("function", ItemKind::Function),
    ("module", ItemKind::Module),
    ("block", ItemKind::Block),
    ("field", ItemKind::Field),
    ("variant", ItemKind::Variant),
    ("value", ItemKind::Value),
    ("use", ItemKind::Use),
    ("statement", ItemKind::Statement),
    ("exception", ItemKind::Exception),
    ("macro", ItemKind::Macro),
];

const REGISTRATIONS: [(&str, Registration); 3] = [
    ("item", Registration::Item),
    ("submodule", Registration::Submodule),
    ("unknown", Registration::Unknown),
];

const CAPTURES: [&str; 14] = [
    "native.mark",
    "native.value",
    "native.item",
    "native.name",
    "native.type",
    "native.body",
    "native.register",
    "native.on",
    "native.target",
    "native.text",
    "native.call",
    "native.callee",
    "native.arg",
    "native.param",
];
/// Captures that stand alone as the anchor of their pattern.
const OTHER_CAPTURES: [&str; 2] = ["native.made", "native.branch"];

/// The rule of each pattern of an export query.
pub(crate) fn rules(query: &Query) -> Result<Vec<NativeRule>, String> {
    let mut names = Vec::new();
    for (slot, name) in query.slots() {
        let private = name.starts_with('_');
        let known = CAPTURES.contains(&name) || OTHER_CAPTURES.contains(&name);
        if !private && !known {
            return Err(format!("unknown capture @{name}"));
        }
        names.push((slot, name));
    }
    let find = |name: &str| names.iter().find(|(_, n)| *n == name).map(|(s, _)| *s);
    (0..query.pattern_count())
        .map(|pattern| {
            let settings = query.settings(pattern);
            let has = |name: &str| {
                find(name).is_some_and(|slot| query.presence(pattern, slot) != Presence::Absent)
            };
            let setting = |key: &str| settings.iter().find(|(k, _)| *k == key).and_then(|s| s.1);
            fn pick<T: Copy>(list: &[(&str, T)], value: &str) -> Result<T, String> {
                let found = list.iter().find(|(name, _)| *name == value);
                found
                    .map(|(_, v)| *v)
                    .ok_or_else(|| format!("unknown setting {value:?}"))
            }
            if let Some(value) = setting("native.mark") {
                return Ok(NativeRule::Mark(pick(&MARKS, value)?));
            }
            if let Some(value) = setting("native.item") {
                return Ok(NativeRule::Item(pick(&ITEMS, value)?));
            }
            if let Some(value) = setting("native.register") {
                return Ok(NativeRule::Register(pick(&REGISTRATIONS, value)?));
            }
            let anchors = [
                ("native.call", NativeRule::Call),
                ("native.param", NativeRule::Param),
                ("native.made", NativeRule::Made),
                ("native.branch", NativeRule::Branch),
            ];
            let anchor = anchors.into_iter().find(|(name, _)| has(name));
            anchor
                .map(|(_, rule)| rule)
                .ok_or_else(|| format!("pattern {pattern} states no rule"))
        })
        .collect()
}

#[derive(Debug)]
pub(crate) struct Item {
    pub kind: ItemKind,
    pub span: Span,
    pub name: Option<Span>,
    /// The type of a block of methods.
    pub ty: Option<Span>,
    pub has_body: bool,
    /// What the attributes before the item say, with their values.
    pub marks: Vec<(Mark, Option<Span>)>,
    /// The item that holds this one.
    pub parent: Option<usize>,
}

impl Item {
    pub fn has(&self, mark: Mark) -> bool {
        self.marks.iter().any(|(m, _)| *m == mark)
    }

    pub fn value(&self, mark: Mark) -> Option<Span> {
        self.marks
            .iter()
            .filter(|(m, _)| *m == mark)
            .find_map(|(_, v)| *v)
    }
}

#[derive(Debug)]
pub(crate) struct Register {
    pub kind: Registration,
    /// The name of the module that gets it.
    pub on: Span,
    /// The code that names what is registered.
    pub target: Option<Span>,
    /// The name that the registration writes.
    pub text: Option<Span>,
}

#[derive(Debug, Default)]
pub(crate) struct Call {
    /// `None` for a macro: its text does not say which argument goes where.
    pub callee: Option<Span>,
    pub args: Vec<Span>,
}

/// The exports of one file.
#[derive(Debug, Default)]
pub(crate) struct CodeExports {
    /// In the order of the text, and an item before the items that it holds.
    pub items: Vec<Item>,
    pub registers: BTreeMap<Span, Register>,
    pub calls: BTreeMap<Span, Call>,
    /// The names of the parameters that hold a module.
    pub params: Vec<Span>,
    /// The name that each new module gets in the code, and the text of its module name.
    pub made: Vec<(Span, Span)>,
    pub branches: Vec<Span>,
}

/// Run the export query of `table` on a file.
pub(crate) fn collect(table: &ExportTable, tree: &Tree, text: &str) -> CodeExports {
    let mut out = CodeExports::default();
    let compiled = table.compiled();
    let slots: HashMap<&str, _> = compiled
        .query
        .slots()
        .into_iter()
        .map(|(slot, name)| (name, slot))
        .collect();
    let mut items: BTreeMap<(Span, u32), Item> = BTreeMap::new();
    let mut marks: BTreeMap<Span, Vec<(Mark, Option<Span>)>> = BTreeMap::new();
    compiled.query.for_each_match(tree, text, |m| {
        let all = |name: &str| slots.get(name).into_iter().flat_map(|s| m.all(*s));
        let first = |name: &str| all(name).next();
        match compiled.rules[m.pattern] {
            NativeRule::Mark(mark) => {
                if let Some(at) = first("native.mark") {
                    let held = marks.entry(at).or_default();
                    let value = first("native.value");
                    // Two patterns can read one setting, one with its value and one without.
                    match held.iter_mut().find(|(m, _)| *m == mark) {
                        Some((_, have)) => *have = have.or(value),
                        None => held.push((mark, value)),
                    }
                }
            }
            NativeRule::Item(kind) => {
                if let Some(span) = first("native.item") {
                    let item = Item {
                        kind,
                        span,
                        name: first("native.name"),
                        ty: first("native.type"),
                        has_body: first("native.body").is_some(),
                        marks: Vec::new(),
                        parent: None,
                    };
                    // A macro that declares a class is no other macro.
                    let place = (span, u32::from(kind == ItemKind::Macro));
                    items.entry(place).or_insert(item);
                }
            }
            NativeRule::Register(kind) => {
                let (Some(whole), Some(on)) = (first("native.register"), first("native.on")) else {
                    return;
                };
                let found = Register {
                    kind,
                    on,
                    target: first("native.target"),
                    text: first("native.text"),
                };
                let held = out.registers.entry(whole).or_insert(found);
                // A pattern that reads the registration wins over the one for the rest.
                if kind < held.kind {
                    held.kind = kind;
                    held.target = first("native.target");
                    held.text = first("native.text");
                }
            }
            NativeRule::Call => {
                let Some(whole) = first("native.call") else {
                    return;
                };
                let call = out.calls.entry(whole).or_default();
                call.callee = first("native.callee");
                call.args.extend(all("native.arg"));
                call.args.sort();
                call.args.dedup();
            }
            NativeRule::Param => out.params.extend(first("native.param")),
            NativeRule::Made => {
                if let (Some(name), Some(text)) = (first("native.made"), first("native.text")) {
                    out.made.push((name, text));
                }
            }
            NativeRule::Branch => out.branches.extend(first("native.branch")),
        }
    });
    // A macro at the place of a declaring macro is that declaration.
    let declaring: Vec<Span> = items
        .values()
        .filter(|i| i.kind == ItemKind::Exception)
        .map(|i| i.span)
        .collect();
    items.retain(|_, i| i.kind != ItemKind::Macro || !declaring.contains(&i.span));
    out.items = items.into_values().collect();
    out.items
        .sort_by_key(|i| (i.span.start, std::cmp::Reverse(i.span.end)));
    nest(&mut out.items);
    attach(&mut out.items, tree, marks);
    out
}

/// Give each item the innermost item that holds it.
fn nest(items: &mut [Item]) {
    let mut open: Vec<usize> = Vec::new();
    for at in 0..items.len() {
        let span = items[at].span;
        while open.last().is_some_and(|o| !items[*o].span.contains(span)) {
            open.pop();
        }
        items[at].parent = open.last().copied();
        open.push(at);
    }
}

/// An attribute says something about the node that follows the attributes.
fn attach(items: &mut [Item], tree: &Tree, marks: BTreeMap<Span, Vec<(Mark, Option<Span>)>>) {
    let mut by_start: HashMap<u32, usize> = HashMap::new();
    for (at, item) in items.iter().enumerate() {
        by_start.entry(item.span.start).or_insert(at);
    }
    for (attribute, said) in marks {
        let Some(annotated) = tree.annotated(attribute) else {
            continue;
        };
        if let Some(&at) = by_start.get(&annotated.start) {
            items[at].marks.extend(said);
        }
    }
}

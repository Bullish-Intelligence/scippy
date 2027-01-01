//! The vocabulary of a query file: capture names, `#set!` settings, and the rule that each
//! pattern states.
//!
//! A pack names its captures. This module is the closed list of the names. A name outside the
//! list, a setting outside the list, or a pattern that does not hold the captures of exactly
//! one rule fails the load of the pack. After the load, the extractor reads a rule and a match
//! and finds every capture that the rule needs.

use std::fmt;

use scippy_model::DeclKind;

use crate::facts::{ANY, FIELDS, LABELS, TYPES, VALUES};
use crate::syntax::{Presence, Query, Slot};

/// The kind of an expression node that a pattern names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExprKind {
    Attr,
    Call,
    Await,
    Try,
    Index,
    Slice,
    Wrap,
    Element,
    Key,
    Union,
    Tuple,
    Str,
    None,
    Cast,
}

impl ExprKind {
    const ALL: [(&'static str, ExprKind); 14] = [
        ("attr", Self::Attr),
        ("call", Self::Call),
        ("await", Self::Await),
        ("try", Self::Try),
        ("index", Self::Index),
        ("slice", Self::Slice),
        ("wrap", Self::Wrap),
        ("element", Self::Element),
        ("key", Self::Key),
        ("union", Self::Union),
        ("tuple", Self::Tuple),
        ("str", Self::Str),
        ("none", Self::None),
        ("cast", Self::Cast),
    ];

    fn from_name(name: &str) -> Option<Self> {
        Self::ALL.iter().find(|(n, _)| *n == name).map(|(_, k)| *k)
    }

    fn name(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(_, k)| *k == self)
            .map_or("", |(n, _)| n)
    }
}

/// How a method takes its receiver. Of several that fit, the last one counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SelfForm {
    Value,
    Ref,
    Mut,
    /// Written with a type of its own.
    Other,
}

/// What the first parameter of a method holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Receiver {
    Instance,
    Class,
}

/// A parameter that collects the extra arguments of a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Packing {
    Positional,
    Keyword,
}

/// A capture name of the closed list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Capture {
    Scope,
    ScopeInner,
    Name,
    Body,
    Visible,
    Definition(DeclKind),
    Type,
    Value,
    Iter,
    Bound,
    Enter,
    Returns,
    Base,
    Import,
    ImportName,
    ImportModule,
    ImportItem,
    ImportGlob,
    Reference,
    ReferenceType,
    ReferenceMember,
    ReferenceObject,
    ReferenceQualified,
    ReferenceCallee,
    ReferenceNamed,
    PathSegment,
    PathModule,
    PathDots,
    Ignore,
    Unbind,
    NoDefinition,
    Owner,
    Loop,
    Choice,
    ChoiceBranch,
    ChoiceDefault,
    Rebinds,
    Maybe,
    MacroReach,
    Deferred,
    Literal,
    Binds,
    BindsMethod,
    Part,
    NoReceiver,
    Embedded,
    Dotted,
    DottedSegment,
    Built,
    Decorated,
    DecoratedDefinition,
    ExportSource,
    ExportSequence,
    ExportElement,
    ExportItem,
    Expr(ExprKind),
    ExprHead,
    ExprMember,
    ExprArg,
    ExprText,
    ExprBuiltin,
    NarrowName,
    NarrowType,
    NarrowRange,
    NarrowAfter,
    TypeParamName,
    TypeParamBound,
    TypeParamRange,
    VisibleAfter,
    VisibleUntil,
    ReferenceAny,
    ReferenceLabel,
    UnitName,
    ReferenceField,
    ReferenceOf,
    MemberOf,
    Path,
    PathScope,
    PathName,
    ImportTree,
    ModuleFile,
    ModuleFilePath,
    Extension,
    ExtensionBody,
    ExtensionType,
    ExtensionInterface,
    ExtensionBlock,
    ExtensionParameter,
    ExtensionArgument,
    ExtensionBase,
    Public,
}

const DECL_KINDS: [DeclKind; 14] = [
    DeclKind::Class,
    DeclKind::Function,
    DeclKind::Variable,
    DeclKind::Parameter,
    DeclKind::Field,
    DeclKind::Interface,
    DeclKind::Enum,
    DeclKind::TypeAlias,
    DeclKind::Namespace,
    DeclKind::TypeParameter,
    DeclKind::Module,
    DeclKind::Section,
    DeclKind::Anchor,
    DeclKind::Alias,
];

/// The names of the captures that have one fixed name.
const FIXED: [(&str, Capture); 89] = [
    ("scope", Capture::Scope),
    ("scope.inner", Capture::ScopeInner),
    ("name", Capture::Name),
    ("body", Capture::Body),
    ("visible", Capture::Visible),
    ("type", Capture::Type),
    ("value", Capture::Value),
    ("iter", Capture::Iter),
    ("bound", Capture::Bound),
    ("enter", Capture::Enter),
    ("returns", Capture::Returns),
    ("base", Capture::Base),
    ("import", Capture::Import),
    ("import.name", Capture::ImportName),
    ("import.module", Capture::ImportModule),
    ("import.item", Capture::ImportItem),
    ("import.glob", Capture::ImportGlob),
    ("reference", Capture::Reference),
    ("reference.type", Capture::ReferenceType),
    ("reference.member", Capture::ReferenceMember),
    ("reference.object", Capture::ReferenceObject),
    ("reference.qualified", Capture::ReferenceQualified),
    ("reference.callee", Capture::ReferenceCallee),
    ("reference.named", Capture::ReferenceNamed),
    ("path.segment", Capture::PathSegment),
    ("path.module", Capture::PathModule),
    ("path.dots", Capture::PathDots),
    ("ignore", Capture::Ignore),
    ("unbind", Capture::Unbind),
    ("no-definition", Capture::NoDefinition),
    ("owner", Capture::Owner),
    ("loop", Capture::Loop),
    ("choice", Capture::Choice),
    ("choice.branch", Capture::ChoiceBranch),
    ("choice.default", Capture::ChoiceDefault),
    ("rebinds", Capture::Rebinds),
    ("maybe", Capture::Maybe),
    ("macro.reach", Capture::MacroReach),
    ("deferred", Capture::Deferred),
    ("literal", Capture::Literal),
    ("binds", Capture::Binds),
    ("binds.method", Capture::BindsMethod),
    ("part", Capture::Part),
    ("no-receiver", Capture::NoReceiver),
    ("embedded", Capture::Embedded),
    ("dotted", Capture::Dotted),
    ("dotted.segment", Capture::DottedSegment),
    ("built", Capture::Built),
    ("decorated", Capture::Decorated),
    ("decorated.definition", Capture::DecoratedDefinition),
    ("exports.source", Capture::ExportSource),
    ("exports.sequence", Capture::ExportSequence),
    ("exports.element", Capture::ExportElement),
    ("exports.item", Capture::ExportItem),
    ("expr.head", Capture::ExprHead),
    ("expr.member", Capture::ExprMember),
    ("expr.arg", Capture::ExprArg),
    ("expr.text", Capture::ExprText),
    ("expr.builtin", Capture::ExprBuiltin),
    ("narrow.name", Capture::NarrowName),
    ("narrow.type", Capture::NarrowType),
    ("narrow.range", Capture::NarrowRange),
    ("narrow.after", Capture::NarrowAfter),
    ("type-param.name", Capture::TypeParamName),
    ("type-param.bound", Capture::TypeParamBound),
    ("type-param.range", Capture::TypeParamRange),
    ("visible.after", Capture::VisibleAfter),
    ("visible.until", Capture::VisibleUntil),
    ("reference.any", Capture::ReferenceAny),
    ("reference.label", Capture::ReferenceLabel),
    ("path", Capture::Path),
    ("path.scope", Capture::PathScope),
    ("path.name", Capture::PathName),
    ("import.tree", Capture::ImportTree),
    ("module-file", Capture::ModuleFile),
    ("module-file.path", Capture::ModuleFilePath),
    ("extension", Capture::Extension),
    ("extension.body", Capture::ExtensionBody),
    ("extension.type", Capture::ExtensionType),
    ("extension.interface", Capture::ExtensionInterface),
    ("extension.block", Capture::ExtensionBlock),
    ("extension.parameter", Capture::ExtensionParameter),
    ("extension.argument", Capture::ExtensionArgument),
    ("extension.base", Capture::ExtensionBase),
    ("public", Capture::Public),
    ("unit.name", Capture::UnitName),
    ("reference.field", Capture::ReferenceField),
    ("reference.of", Capture::ReferenceOf),
    ("member-of", Capture::MemberOf),
];

impl Capture {
    /// The capture of a name, or `None` for a name outside the list.
    fn from_name(name: &str) -> Option<Self> {
        if let Some(code) = name.strip_prefix("definition.") {
            return DECL_KINDS
                .iter()
                .find(|k| k.code() == code)
                .map(|k| Self::Definition(*k));
        }
        if let Some(kind) = name.strip_prefix("expr.").and_then(ExprKind::from_name) {
            return Some(Self::Expr(kind));
        }
        FIXED.iter().find(|(n, _)| *n == name).map(|(_, c)| *c)
    }

    fn name(self) -> String {
        match self {
            Self::Definition(kind) => format!("definition.{}", kind.code()),
            Self::Expr(kind) => format!("expr.{}", ExprKind::name(kind)),
            other => FIXED
                .iter()
                .find(|(_, c)| *c == other)
                .map_or_else(String::new, |(n, _)| (*n).to_owned()),
        }
    }
}

/// The rule that a pattern states. Each pattern states exactly one.
#[derive(Clone, Debug)]
pub(crate) enum Rule {
    /// A node that opens a scope.
    Scope(ScopeRule),
    /// A declaration.
    Definition(DefinitionRule),
    /// A name that an import binds.
    Import(ImportRule),
    /// A star import: it can bring every public name of a module.
    Glob { module: Slot },
    /// A name that stands alone.
    Plain(Slot),
    /// A name that stands for a type in a pack with separate type and value namespaces.
    PlainType(Slot),
    /// A name that can stand for a type or a value, such as a name in the text of a macro call.
    PlainAny(Slot),
    /// The name of a label, which only a label declares.
    PlainLabel(Slot),
    /// The last name of a path of names, in what the names before it stand for.
    Scoped(ScopedRule),
    /// An import that holds a tree of paths. `[import-tree]` of the pack names its nodes.
    ImportTree(Slot),
    /// A name that stands for a module with its own file.
    ModuleFile { name: Slot, path: Option<Slot> },
    /// A block that adds names to a type.
    Extension {
        whole: Slot,
        body: Slot,
        ty: Slot,
        interface: Option<Slot>,
    },
    /// A parameter that an extension block declares.
    ExtensionParameter { block: Slot, name: Slot },
    /// An argument of the type of an extension block, and that type without its arguments.
    /// `elided` is the text of an argument that stands for a parameter that has no name.
    ExtensionArgument {
        block: Slot,
        base: Slot,
        argument: Slot,
        elided: Option<String>,
    },
    /// The declaration or the import is visible outside its module.
    Public(Slot),
    /// The name that a file gives its unit.
    UnitName(Slot),
    /// The name after a dot.
    Member(MemberRule),
    /// A call with a named argument: the name is a parameter of the callee.
    Named { name: Slot, callee: Slot },
    /// A name that is a field of a written type, such as a key in a literal of the type. When
    /// the type surely has no such member, it is a plain name.
    Field { name: Slot, of: Slot },
    /// A segment of a module path.
    PathSegment {
        segment: Slot,
        module: Slot,
        dots: Option<Slot>,
    },
    /// Names inside this node are not references.
    Ignore(Slot),
    /// A declaration of the name in this scope binds no new name.
    Unbind(Slot),
    /// The name at this place declares nothing, whatever other patterns say: it reads and
    /// writes a name that a declaration elsewhere binds.
    NoDefinition(Slot),
    /// A loop: its code can run again, so a name that the loop binds is visible from all of it.
    Loop(Slot),
    /// A branch of a statement that runs one of its branches at most. The default branch runs when
    /// no other one does. A name that every branch of a statement with a default binds hides, after
    /// the statement, the bindings before it.
    Choice {
        whole: Slot,
        branch: Slot,
        default: bool,
    },
    /// A declaration that always binds its name: it hides, after itself, the bindings before it.
    Rebinds(Slot),
    /// A declaration that something in its head builds, such as a metaclass.
    Built(Slot),
    /// Code that can bind nothing: it can be skipped, as a block can, or it only names what it
    /// declares.
    Maybe(Slot),
    /// Code that a macro can change.
    MacroReach(Slot),
    /// Code in this span runs later than its place in the text says, such as an annotation that
    /// the program reads as a text. It sees every binding.
    Deferred(Slot),
    /// A target that binds names: every name that the target holds, through the container nodes
    /// that `[targets]` of the pack lists, is a variable.
    Binds(BindsRule),
    /// The first parameter of a function is no receiver, whatever other patterns say, such as the
    /// first parameter of a static method.
    NoReceiver(Slot),
    /// The text of a string that holds code, such as a quoted annotation. The engine reads the code
    /// when the text is one piece, and the references of the code get their own spans.
    Embedded(Slot),
    /// One name of a path of names in one node, such as `a.b.c`, that is not an expression. Every
    /// name after the first is a member of the path before it.
    Dotted { whole: Slot, segment: Slot },
    /// A declaration with decorators. A summary of the declaration starts at the decorators.
    Decorated { whole: Slot, definition: Slot },
    /// A line of the list of names that a module exports.
    Export(ExportRule),
    /// An expression node for the type layer.
    Expr(ExprRule),
    /// An expression that writes a value of a built-in class.
    Literal { whole: Slot, class: String },
    /// A test that shows the type of a name: inside `range`, the name has the type `ty`. When the
    /// test has an `after` node, the type holds only from the end of that node.
    Narrow {
        name: Slot,
        ty: Slot,
        range: Slot,
        after: Option<Slot>,
    },
    /// A type parameter of a function or a class: inside `range`, the name stands for its bound.
    TypeParam { name: Slot, ty: Slot, range: Slot },
}

/// A part of an assignment to the list of exported names. The patterns of the pack say which
/// name holds the list. The engine reads the lists that are written out in full.
#[derive(Clone, Debug)]
pub(crate) struct ExportRule {
    /// The expression that the code assigns to the list.
    pub source: Slot,
    /// The expression is a sequence of elements.
    pub sequence: Option<Slot>,
    /// An element of the sequence.
    pub element: Option<Slot>,
    /// The text of the element, when the element is a string.
    pub item: Option<Slot>,
}

#[derive(Clone, Debug)]
pub(crate) struct BindsRule {
    pub target: Slot,
    pub value: Option<Slot>,
    /// The written type of the value that the target takes apart.
    pub ty: Option<Slot>,
    /// The method that takes the closure whose parameters the target holds.
    pub method: Option<Slot>,
    /// The target takes what a loop over the value yields.
    pub element: bool,
    pub range: RangeRule,
}

/// The part of its scope in which a name is visible. Without the captures it is the whole scope.
#[derive(Clone, Debug)]
pub(crate) struct RangeRule {
    /// The name is visible from the end of this node on.
    pub after: Option<Slot>,
    /// The name is visible up to the end of this node.
    pub until: Option<Slot>,
}

#[derive(Clone, Debug)]
pub(crate) struct ScopedRule {
    pub whole: Option<Slot>,
    pub scope: Option<Slot>,
    pub name: Slot,
    pub namespace: u8,
}

#[derive(Clone, Debug)]
pub(crate) struct ScopeRule {
    pub whole: Slot,
    /// The part of the scope that its code reads. The rest reads the parent scope.
    pub inner: Option<Slot>,
    /// The names of the scope are invisible to the scopes inside it.
    pub hide_from_children: bool,
    /// The scope holds members that other code reaches through a value.
    pub members: bool,
    /// The code of the scope runs in the order of the text: a name is bound from its first
    /// binding on.
    pub in_order: bool,
    /// The code of the scope runs later than the code around it, so it sees every binding of
    /// the scopes around it.
    pub deferred: bool,
    pub qualified: bool,
    pub isolated: bool,
    pub hides_locals: bool,
    /// The scope is a part of an expression.
    pub expression: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct DefinitionRule {
    pub kind: DeclKind,
    pub whole: Slot,
    pub name: Slot,
    pub body: Option<Slot>,
    pub visible: Option<Slot>,
    pub ty: Option<Slot>,
    pub value: Option<Slot>,
    pub iter: Option<Slot>,
    /// A bound or a constraint of the type that the name stands for.
    pub bound: Option<Slot>,
    pub part: Option<Slot>,
    pub enter: Option<Slot>,
    pub returns: Option<Slot>,
    pub base: Option<Slot>,
    /// The identifier that holds the value whose member the declaration is. The declaration is a
    /// member of the class of the method when the identifier names the receiver of the method.
    pub owner: Option<Slot>,
    /// The members of the bases count as those of the class itself.
    pub merged_bases: bool,
    /// The name of a type. The declaration is a member of that type, though it stands outside
    /// the body of the type.
    pub member_of: Option<Slot>,
    /// The name of the declaration is a reference too, such as a field that names its type.
    pub also_reference: bool,
    /// The declaration has no name, such as a record type that is written where it is used.
    /// `name` is the word that opens it. Nothing can name it and no list holds it, and a written
    /// type at its place is the class itself.
    pub unnamed: bool,
    /// When the scope already has an earlier binding of the name, this declares nothing and the
    /// name is a reference.
    pub redeclares: bool,
    /// The element of the value is the place of the name among its siblings.
    pub element_by_position: bool,
    /// The name is not visible in the head of its own declaration: the part before the body.
    pub hidden_in_head: bool,
    /// The parameter stands before the marker of the positional-only parameters, so a named
    /// argument never names it.
    pub positional_only: bool,
    /// The name binds in the nearest scope around it that is no part of an expression.
    pub outward: bool,
    pub is_async: bool,
    pub takes: Option<SelfForm>,
    pub property: bool,
    pub element: Option<usize>,
    pub receiver: Option<Receiver>,
    pub packing: Option<Packing>,
    pub range: RangeRule,
    pub namespace: Option<u8>,
}

#[derive(Clone, Debug)]
pub(crate) struct ImportRule {
    pub whole: Slot,
    /// Without it, the name comes from the target of the import.
    pub name: Option<Slot>,
    pub module: Slot,
    pub item: Option<Slot>,
}

#[derive(Clone, Debug)]
pub(crate) enum MemberRule {
    Bare {
        name: Slot,
    },
    Qualified {
        name: Slot,
        object: Slot,
        whole: Slot,
        namespace: u8,
    },
}

/// An expression node, with the captures that its kind needs.
#[derive(Clone, Debug)]
pub(crate) enum ExprRule {
    Attr {
        whole: Slot,
        head: Slot,
        member: Slot,
    },
    Call {
        whole: Slot,
        head: Slot,
    },
    Await {
        whole: Slot,
        head: Slot,
    },
    Try {
        whole: Slot,
        head: Slot,
    },
    Slice {
        whole: Slot,
        head: Slot,
    },
    Index {
        whole: Slot,
        head: Slot,
        args: Option<Slot>,
    },
    Wrap {
        whole: Slot,
        head: Slot,
    },
    Element {
        whole: Slot,
        head: Slot,
        key: bool,
    },
    Union {
        whole: Slot,
        args: Option<Slot>,
    },
    Tuple {
        whole: Slot,
        args: Option<Slot>,
    },
    Str {
        whole: Slot,
        text: Slot,
    },
    None {
        whole: Slot,
    },
    /// A value or a written type that has the written type at `head`.
    Cast {
        whole: Slot,
        head: Slot,
    },
    /// The value of a call of a built-in function, by another rule: `name` is the callee, and
    /// the rule holds only when nothing but the built-ins binds that name.
    Builtin {
        name: Slot,
        value: Box<ExprRule>,
    },
    /// A written container type with no name, which the pack names.
    Container {
        whole: Slot,
        class: String,
        args: Option<Slot>,
    },
}

/// A pattern that does not state exactly one valid rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RuleError(String);

impl RuleError {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for RuleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The rules of every pattern of a query, in the order of the patterns.
pub(crate) fn rules_of(query: &Query) -> Result<Vec<Rule>, RuleError> {
    let mut names = Vec::new();
    for (slot, name) in query.slots() {
        if name.starts_with('_') {
            continue;
        }
        let capture = Capture::from_name(name)
            .ok_or_else(|| RuleError::new(format!("unknown capture @{name}")))?;
        names.push((slot, capture, name.to_owned()));
    }
    (0..query.pattern_count())
        .map(|pattern| {
            let mut shape = Shape::new(query, pattern, &names);
            shape
                .rule()
                .map_err(|e| RuleError::new(format!("pattern {}: {e}", pattern + 1)))
        })
        .collect()
}

/// The captures and the settings of one pattern, each one used at most once.
struct Shape<'q> {
    found: Vec<Found>,
    settings: Vec<Setting<'q>>,
}

struct Found {
    capture: Capture,
    slot: Slot,
    name: String,
    presence: Presence,
    used: bool,
}

struct Setting<'q> {
    key: &'q str,
    value: Option<&'q str>,
    used: bool,
}

impl<'q> Shape<'q> {
    fn new(query: &'q Query, pattern: usize, names: &[(Slot, Capture, String)]) -> Self {
        let found = names
            .iter()
            .map(|(slot, capture, name)| Found {
                capture: *capture,
                slot: *slot,
                name: name.clone(),
                presence: query.presence(pattern, *slot),
                used: false,
            })
            .filter(|f| f.presence != Presence::Absent)
            .collect();
        let settings = query
            .settings(pattern)
            .into_iter()
            .map(|(key, value)| Setting {
                key,
                value,
                used: false,
            })
            .collect();
        Self { found, settings }
    }

    fn has(&self, capture: Capture) -> bool {
        self.found.iter().any(|f| f.capture == capture)
    }

    fn take(&mut self, capture: Capture) -> Option<&mut Found> {
        let found = self.found.iter_mut().find(|f| f.capture == capture)?;
        found.used = true;
        Some(found)
    }

    /// A capture that every match holds exactly once.
    fn required(&mut self, capture: Capture) -> Result<Slot, RuleError> {
        match self.take(capture) {
            Some(f) if f.presence == Presence::Always => Ok(f.slot),
            Some(f) => Err(RuleError::new(format!(
                "@{} is not in every match, or repeats",
                f.name
            ))),
            None => Err(RuleError::new(format!(
                "the rule needs @{}",
                capture.name()
            ))),
        }
    }

    /// A capture that a match holds once or not at all.
    fn optional(&mut self, capture: Capture) -> Result<Option<Slot>, RuleError> {
        match self.take(capture) {
            Some(f) if f.presence == Presence::Repeated => {
                Err(RuleError::new(format!("@{} repeats", f.name)))
            }
            Some(f) => Ok(Some(f.slot)),
            None => Ok(None),
        }
    }

    /// A capture that a match can hold several times.
    fn repeated(&mut self, capture: Capture) -> Option<Slot> {
        self.take(capture).map(|f| f.slot)
    }

    fn setting(&mut self, key: &str) -> Option<Result<&'q str, RuleError>> {
        let setting = self.settings.iter_mut().find(|s| s.key == key)?;
        setting.used = true;
        Some(
            setting
                .value
                .ok_or_else(|| RuleError::new(format!("the setting {key} needs a value"))),
        )
    }

    fn flag(&mut self, key: &str) -> Result<bool, RuleError> {
        match self.setting(key) {
            None => Ok(false),
            Some(Ok("true")) => Ok(true),
            Some(Ok(other)) => Err(RuleError::new(format!("{key} is `true`, not `{other}`"))),
            Some(Err(e)) => Err(e),
        }
    }

    fn choice<T: Copy>(
        &mut self,
        key: &str,
        choices: &[(&str, T)],
    ) -> Result<Option<T>, RuleError> {
        let Some(value) = self.setting(key) else {
            return Ok(None);
        };
        let value = value?;
        choices
            .iter()
            .find(|(name, _)| *name == value)
            .map(|(_, v)| Some(*v))
            .ok_or_else(|| RuleError::new(format!("{key} does not take `{value}`")))
    }

    /// The one rule of the pattern. Every capture and every setting must serve it.
    fn rule(&mut self) -> Result<Rule, RuleError> {
        let anchors = self.anchors();
        let rule = match anchors.as_slice() {
            [] => return Err(RuleError::new("no capture states a rule")),
            [anchor] => self.rule_for(*anchor)?,
            many => {
                return Err(RuleError::new(format!(
                    "the captures of {} rules are mixed",
                    many.len()
                )));
            }
        };
        self.finish()?;
        Ok(rule)
    }

    fn anchors(&self) -> Vec<Anchor> {
        let mut anchors = Vec::new();
        for f in &self.found {
            if let Some(anchor) = Anchor::of(f.capture)
                && !anchors.contains(&anchor)
            {
                anchors.push(anchor);
            }
        }
        anchors
    }

    fn finish(&self) -> Result<(), RuleError> {
        if let Some(f) = self.found.iter().find(|f| !f.used) {
            return Err(RuleError::new(format!(
                "@{} does not serve the rule",
                f.name
            )));
        }
        if let Some(s) = self.settings.iter().find(|s| !s.used) {
            return Err(RuleError::new(format!(
                "the setting {} does not serve the rule",
                s.key
            )));
        }
        Ok(())
    }

    fn rule_for(&mut self, anchor: Anchor) -> Result<Rule, RuleError> {
        use Capture as C;
        Ok(match anchor {
            Anchor::Scope => Rule::Scope(ScopeRule {
                whole: self.required(C::Scope)?,
                inner: self.optional(C::ScopeInner)?,
                hide_from_children: self.flag("scope.hide-from-children")?,
                members: self.flag("scope.members")?,
                in_order: self.flag("scope.in-order")?,
                deferred: self.flag("scope.deferred")?,
                qualified: self.flag("scope.qualified")?,
                isolated: self.flag("scope.isolated")?,
                hides_locals: self.flag("scope.hides-locals")?,
                expression: self.flag("scope.expression")?,
            }),
            Anchor::Definition(kind) => Rule::Definition(self.definition(kind)?),
            Anchor::Import => self.import()?,
            Anchor::Plain => Rule::Plain(self.required(C::Reference)?),
            Anchor::PlainType => Rule::PlainType(self.required(C::ReferenceType)?),
            Anchor::PlainAny => Rule::PlainAny(self.required(C::ReferenceAny)?),
            Anchor::PlainLabel => Rule::PlainLabel(self.required(C::ReferenceLabel)?),
            Anchor::Scoped => Rule::Scoped(ScopedRule {
                whole: self.optional(C::Path)?,
                scope: self.optional(C::PathScope)?,
                name: self.required(C::PathName)?,
                namespace: self
                    .namespace("path.namespace")?
                    .ok_or_else(|| RuleError::new("the rule needs path.namespace"))?,
            }),
            Anchor::ImportTree => Rule::ImportTree(self.required(C::ImportTree)?),
            Anchor::ModuleFile => Rule::ModuleFile {
                name: self.required(C::ModuleFile)?,
                path: self.optional(C::ModuleFilePath)?,
            },
            Anchor::Extension => Rule::Extension {
                whole: self.required(C::Extension)?,
                body: self.required(C::ExtensionBody)?,
                ty: self.required(C::ExtensionType)?,
                interface: self.optional(C::ExtensionInterface)?,
            },
            Anchor::ExtensionParameter => Rule::ExtensionParameter {
                block: self.required(C::ExtensionBlock)?,
                name: self.required(C::ExtensionParameter)?,
            },
            Anchor::ExtensionArgument => Rule::ExtensionArgument {
                block: self.required(C::ExtensionBlock)?,
                base: self.required(C::ExtensionBase)?,
                argument: self.required(C::ExtensionArgument)?,
                elided: self
                    .setting("extension.elided")
                    .transpose()?
                    .map(str::to_owned),
            },
            Anchor::Public => Rule::Public(self.required(C::Public)?),
            Anchor::UnitName => Rule::UnitName(self.required(C::UnitName)?),
            Anchor::Member => Rule::Member(self.member()?),
            Anchor::Named => Rule::Named {
                name: self.required(C::ReferenceNamed)?,
                callee: self.required(C::ReferenceCallee)?,
            },
            Anchor::Field => Rule::Field {
                name: self.required(C::ReferenceField)?,
                of: self.required(C::ReferenceOf)?,
            },
            Anchor::PathSegment => Rule::PathSegment {
                segment: self.required(C::PathSegment)?,
                module: self.required(C::PathModule)?,
                dots: self.optional(C::PathDots)?,
            },
            Anchor::Ignore => Rule::Ignore(self.required(C::Ignore)?),
            Anchor::Unbind => Rule::Unbind(self.required(C::Unbind)?),
            Anchor::NoDefinition => Rule::NoDefinition(self.required(C::NoDefinition)?),
            Anchor::Loop => Rule::Loop(self.required(C::Loop)?),
            Anchor::Choice => Rule::Choice {
                whole: self.required(C::Choice)?,
                branch: self.required(C::ChoiceBranch)?,
                default: false,
            },
            Anchor::ChoiceDefault => Rule::Choice {
                whole: self.required(C::Choice)?,
                branch: self.required(C::ChoiceDefault)?,
                default: true,
            },
            Anchor::Rebinds => Rule::Rebinds(self.required(C::Rebinds)?),
            Anchor::Built => Rule::Built(self.required(C::Built)?),
            Anchor::Maybe => Rule::Maybe(self.required(C::Maybe)?),
            Anchor::MacroReach => Rule::MacroReach(self.required(C::MacroReach)?),
            Anchor::Literal => Rule::Literal {
                whole: self.required(C::Literal)?,
                class: self
                    .setting("literal.class")
                    .ok_or_else(|| RuleError::new("the rule needs literal.class"))??
                    .to_owned(),
            },
            Anchor::Deferred => Rule::Deferred(self.required(C::Deferred)?),
            Anchor::Binds => Rule::Binds(BindsRule {
                target: self.required(C::Binds)?,
                value: self.optional(C::Value)?,
                ty: self.optional(C::Type)?,
                method: self.optional(C::BindsMethod)?,
                element: match self.setting("binds.step") {
                    None => false,
                    Some(Ok("element")) => true,
                    Some(value) => {
                        let value = value?;
                        return Err(RuleError::new(format!(
                            "binds.step is element, not `{value}`"
                        )));
                    }
                },
                range: self.range()?,
            }),
            Anchor::NoReceiver => Rule::NoReceiver(self.required(C::NoReceiver)?),
            Anchor::Embedded => Rule::Embedded(self.required(C::Embedded)?),
            Anchor::Dotted => Rule::Dotted {
                whole: self.required(C::Dotted)?,
                segment: self.required(C::DottedSegment)?,
            },
            Anchor::Decorated => Rule::Decorated {
                whole: self.required(C::Decorated)?,
                definition: self.required(C::DecoratedDefinition)?,
            },
            Anchor::Export => Rule::Export(ExportRule {
                source: self.required(C::ExportSource)?,
                sequence: self.optional(C::ExportSequence)?,
                element: self.optional(C::ExportElement)?,
                item: self.optional(C::ExportItem)?,
            }),
            Anchor::Expr(kind) => {
                let value = self.expression(kind)?;
                Rule::Expr(match self.optional(Capture::ExprBuiltin)? {
                    Some(name) => ExprRule::Builtin {
                        name,
                        value: Box::new(value),
                    },
                    None => value,
                })
            }
            Anchor::Narrow => Rule::Narrow {
                name: self.required(C::NarrowName)?,
                ty: self.required(C::NarrowType)?,
                range: self.required(C::NarrowRange)?,
                after: self.optional(C::NarrowAfter)?,
            },
            Anchor::TypeParam => Rule::TypeParam {
                name: self.required(C::TypeParamName)?,
                ty: self.required(C::TypeParamBound)?,
                range: self.required(C::TypeParamRange)?,
            },
        })
    }

    fn definition(&mut self, kind: DeclKind) -> Result<DefinitionRule, RuleError> {
        use Capture as C;
        let merged_bases = match self.setting("definition.bases") {
            None => false,
            Some(Ok("merged")) => true,
            Some(value) => {
                let value = value?;
                return Err(RuleError::new(format!(
                    "definition.bases is merged, not `{value}`"
                )));
            }
        };
        let (element_by_position, element) = match self.setting("definition.element") {
            None => (false, None),
            Some(Ok("by-position")) => (true, None),
            Some(value) => {
                let value = value?;
                let number = value.parse().map_err(|_| {
                    RuleError::new(format!("definition.element is a number, not `{value}`"))
                })?;
                (false, Some(number))
            }
        };
        Ok(DefinitionRule {
            kind,
            whole: self.required(C::Definition(kind))?,
            name: self.required(C::Name)?,
            body: self.optional(C::Body)?,
            visible: self.optional(C::Visible)?,
            ty: self.optional(C::Type)?,
            value: self.optional(C::Value)?,
            iter: self.optional(C::Iter)?,
            bound: self.optional(C::Bound)?,
            part: self.optional(C::Part)?,
            enter: self.optional(C::Enter)?,
            returns: self.optional(C::Returns)?,
            base: self.optional(C::Base)?,
            merged_bases,
            owner: self.optional(C::Owner)?,
            member_of: self.optional(C::MemberOf)?,
            also_reference: self.flag("definition.also-reference")?,
            redeclares: self.flag("definition.redeclares")?,
            unnamed: self.flag("definition.unnamed")?,
            element_by_position,
            hidden_in_head: self.flag("definition.hidden-in-head")?,
            positional_only: self.flag("definition.positional")?,
            outward: self.flag("definition.outward")?,
            is_async: self.flag("definition.async")?,
            takes: self.choice(
                "definition.takes",
                &[
                    ("value", SelfForm::Value),
                    ("ref", SelfForm::Ref),
                    ("mut", SelfForm::Mut),
                    ("other", SelfForm::Other),
                ],
            )?,
            property: self.flag("definition.property")?,
            element,
            receiver: self.choice(
                "definition.receiver",
                &[("instance", Receiver::Instance), ("class", Receiver::Class)],
            )?,
            packing: self.choice(
                "definition.packing",
                &[
                    ("positional", Packing::Positional),
                    ("keyword", Packing::Keyword),
                ],
            )?,
            range: self.range()?,
            namespace: self.namespace("definition.namespace")?,
        })
    }

    fn range(&mut self) -> Result<RangeRule, RuleError> {
        Ok(RangeRule {
            after: self.optional(Capture::VisibleAfter)?,
            until: self.optional(Capture::VisibleUntil)?,
        })
    }

    fn namespace(&mut self, key: &str) -> Result<Option<u8>, RuleError> {
        self.choice(
            key,
            &[
                ("value", VALUES),
                ("type", TYPES),
                ("any", ANY),
                ("field", FIELDS),
                ("label", LABELS),
            ],
        )
    }

    fn import(&mut self) -> Result<Rule, RuleError> {
        use Capture as C;
        let whole = self.required(C::Import)?;
        let module = self.required(C::ImportModule)?;
        if self.has(C::ImportGlob) {
            self.required(C::ImportGlob)?;
            return Ok(Rule::Glob { module });
        }
        if self
            .choice("import.name", &[("from-target", ())])?
            .is_some()
        {
            return Ok(Rule::Import(ImportRule {
                whole,
                name: None,
                module,
                item: None,
            }));
        }
        Ok(Rule::Import(ImportRule {
            whole,
            name: Some(self.required(C::ImportName)?),
            module,
            item: self.optional(C::ImportItem)?,
        }))
    }

    fn member(&mut self) -> Result<MemberRule, RuleError> {
        use Capture as C;
        let name = self.required(C::ReferenceMember)?;
        if !(self.has(C::ReferenceQualified) || self.has(C::ReferenceObject)) {
            return Ok(MemberRule::Bare { name });
        }
        Ok(MemberRule::Qualified {
            name,
            object: self.required(C::ReferenceObject)?,
            whole: self.required(C::ReferenceQualified)?,
            namespace: self.namespace("reference.namespace")?.unwrap_or(VALUES),
        })
    }

    fn expression(&mut self, kind: ExprKind) -> Result<ExprRule, RuleError> {
        use Capture as C;
        let whole = self.required(C::Expr(kind))?;
        if kind == ExprKind::Index
            && let Some(class) = self.setting("expr.class")
        {
            return Ok(ExprRule::Container {
                whole,
                class: class?.to_owned(),
                args: self.repeated(C::ExprArg),
            });
        }
        Ok(match kind {
            ExprKind::Attr => ExprRule::Attr {
                whole,
                head: self.required(C::ExprHead)?,
                member: self.required(C::ExprMember)?,
            },
            ExprKind::Call => ExprRule::Call {
                whole,
                head: self.required(C::ExprHead)?,
            },
            ExprKind::Await => ExprRule::Await {
                whole,
                head: self.required(C::ExprHead)?,
            },
            ExprKind::Try => ExprRule::Try {
                whole,
                head: self.required(C::ExprHead)?,
            },
            ExprKind::Wrap => ExprRule::Wrap {
                whole,
                head: self.required(C::ExprHead)?,
            },
            ExprKind::Element | ExprKind::Key => ExprRule::Element {
                whole,
                head: self.required(C::ExprHead)?,
                key: kind == ExprKind::Key,
            },
            ExprKind::Slice => ExprRule::Slice {
                whole,
                head: self.required(C::ExprHead)?,
            },
            ExprKind::Index => ExprRule::Index {
                whole,
                head: self.required(C::ExprHead)?,
                args: self.repeated(C::ExprArg),
            },
            ExprKind::Union => ExprRule::Union {
                whole,
                args: self.repeated(C::ExprArg),
            },
            ExprKind::Tuple => ExprRule::Tuple {
                whole,
                args: self.repeated(C::ExprArg),
            },
            ExprKind::Str => ExprRule::Str {
                whole,
                text: self.required(C::ExprText)?,
            },
            ExprKind::None => ExprRule::None { whole },
            ExprKind::Cast => ExprRule::Cast {
                whole,
                head: self.required(C::ExprHead)?,
            },
        })
    }
}

/// The group of captures that states one rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Anchor {
    Scope,
    Definition(DeclKind),
    Import,
    Plain,
    PlainType,
    PlainAny,
    PlainLabel,
    Scoped,
    ImportTree,
    ModuleFile,
    Extension,
    ExtensionParameter,
    ExtensionArgument,
    Public,
    UnitName,
    Member,
    Named,
    Field,
    PathSegment,
    Ignore,
    Unbind,
    NoDefinition,
    Loop,
    Choice,
    ChoiceDefault,
    Rebinds,
    Built,
    Maybe,
    MacroReach,
    Deferred,
    Literal,
    Binds,
    NoReceiver,
    Embedded,
    Dotted,
    Decorated,
    Export,
    Expr(ExprKind),
    Narrow,
    TypeParam,
}

impl Anchor {
    fn of(capture: Capture) -> Option<Self> {
        Some(match capture {
            Capture::Scope => Self::Scope,
            Capture::Definition(kind) => Self::Definition(kind),
            Capture::ImportName | Capture::ImportModule | Capture::ImportGlob => Self::Import,
            Capture::Reference => Self::Plain,
            Capture::ReferenceType => Self::PlainType,
            Capture::ReferenceAny => Self::PlainAny,
            Capture::ReferenceLabel => Self::PlainLabel,
            Capture::PathName => Self::Scoped,
            Capture::ImportTree => Self::ImportTree,
            Capture::ModuleFile => Self::ModuleFile,
            Capture::Extension => Self::Extension,
            Capture::ExtensionParameter => Self::ExtensionParameter,
            Capture::ExtensionArgument => Self::ExtensionArgument,
            Capture::Public => Self::Public,
            Capture::UnitName => Self::UnitName,
            Capture::ReferenceMember => Self::Member,
            Capture::ReferenceNamed => Self::Named,
            Capture::ReferenceField => Self::Field,
            Capture::PathSegment => Self::PathSegment,
            Capture::Ignore => Self::Ignore,
            Capture::Unbind => Self::Unbind,
            Capture::NoDefinition => Self::NoDefinition,
            Capture::Loop => Self::Loop,
            Capture::ChoiceBranch => Self::Choice,
            Capture::ChoiceDefault => Self::ChoiceDefault,
            Capture::Rebinds => Self::Rebinds,
            Capture::Built => Self::Built,
            Capture::Maybe => Self::Maybe,
            Capture::MacroReach => Self::MacroReach,
            Capture::Deferred => Self::Deferred,
            Capture::Literal => Self::Literal,
            Capture::Binds => Self::Binds,
            Capture::NoReceiver => Self::NoReceiver,
            Capture::Embedded => Self::Embedded,
            Capture::DottedSegment => Self::Dotted,
            Capture::Decorated => Self::Decorated,
            Capture::ExportSource => Self::Export,
            Capture::Expr(kind) => Self::Expr(kind),
            Capture::NarrowName => Self::Narrow,
            Capture::TypeParamName => Self::TypeParam,
            _ => return None,
        })
    }
}

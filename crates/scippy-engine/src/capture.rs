//! The vocabulary of a query file: capture names, `#set!` settings, and the rule that each
//! pattern states.
//!
//! A pack names its captures. This module is the closed list of the names. A name outside the
//! list, a setting outside the list, or a pattern that does not hold the captures of exactly
//! one rule fails the load of the pack. After the load, the extractor reads a rule and a match
//! and finds every capture that the rule needs.

use std::fmt;

use scippy_model::DeclKind;

use crate::syntax::{Presence, Query, Slot};

/// The kind of an expression node that a pattern names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExprKind {
    Attr,
    Call,
    Await,
    Index,
    Wrap,
    Union,
    Tuple,
    Str,
    None,
}

impl ExprKind {
    const ALL: [(&'static str, ExprKind); 9] = [
        ("attr", Self::Attr),
        ("call", Self::Call),
        ("await", Self::Await),
        ("index", Self::Index),
        ("wrap", Self::Wrap),
        ("union", Self::Union),
        ("tuple", Self::Tuple),
        ("str", Self::Str),
        ("none", Self::None),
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
    Deferred,
    Binds,
    NoReceiver,
    Embedded,
    Dotted,
    DottedSegment,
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
    NarrowName,
    NarrowType,
    NarrowRange,
    NarrowAfter,
    TypeParamName,
    TypeParamBound,
    TypeParamRange,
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
const FIXED: [(&str, Capture); 55] = [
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
    ("deferred", Capture::Deferred),
    ("binds", Capture::Binds),
    ("no-receiver", Capture::NoReceiver),
    ("embedded", Capture::Embedded),
    ("dotted", Capture::Dotted),
    ("dotted.segment", Capture::DottedSegment),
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
    ("narrow.name", Capture::NarrowName),
    ("narrow.type", Capture::NarrowType),
    ("narrow.range", Capture::NarrowRange),
    ("narrow.after", Capture::NarrowAfter),
    ("type-param.name", Capture::TypeParamName),
    ("type-param.bound", Capture::TypeParamBound),
    ("type-param.range", Capture::TypeParamRange),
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
    /// The name after a dot.
    Member(MemberRule),
    /// A call with a named argument: the name is a parameter of the callee.
    Named { name: Slot, callee: Slot },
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
    /// Code in this span runs later than its place in the text says, such as an annotation that
    /// the program reads as a text. It sees every binding.
    Deferred(Slot),
    /// A target that binds names: every name that the target holds, through the container nodes
    /// that `[targets]` of the pack lists, is a variable.
    Binds(Slot),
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
    pub enter: Option<Slot>,
    pub returns: Option<Slot>,
    pub base: Option<Slot>,
    /// The identifier that holds the value whose member the declaration is. The declaration is a
    /// member of the class of the method when the identifier names the receiver of the method.
    pub owner: Option<Slot>,
    /// The name is not visible in the head of its own declaration: the part before the body.
    pub hidden_in_head: bool,
    /// The parameter stands before the marker of the positional-only parameters, so a named
    /// argument never names it.
    pub positional_only: bool,
    pub is_async: bool,
    pub property: bool,
    pub element: Option<usize>,
    pub receiver: Option<Receiver>,
    pub packing: Option<Packing>,
}

#[derive(Clone, Debug)]
pub(crate) struct ImportRule {
    pub whole: Slot,
    pub name: Slot,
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
    Index {
        whole: Slot,
        head: Slot,
        args: Option<Slot>,
    },
    Wrap {
        whole: Slot,
        head: Slot,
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

    fn number(&mut self, key: &str) -> Result<Option<usize>, RuleError> {
        let Some(value) = self.setting(key) else {
            return Ok(None);
        };
        let value = value?;
        value
            .parse()
            .map(Some)
            .map_err(|_| RuleError::new(format!("{key} is a number, not `{value}`")))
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
            }),
            Anchor::Definition(kind) => Rule::Definition(self.definition(kind)?),
            Anchor::Import => self.import()?,
            Anchor::Plain => Rule::Plain(self.required(C::Reference)?),
            Anchor::PlainType => Rule::PlainType(self.required(C::ReferenceType)?),
            Anchor::Member => Rule::Member(self.member()?),
            Anchor::Named => Rule::Named {
                name: self.required(C::ReferenceNamed)?,
                callee: self.required(C::ReferenceCallee)?,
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
            Anchor::Deferred => Rule::Deferred(self.required(C::Deferred)?),
            Anchor::Binds => Rule::Binds(self.required(C::Binds)?),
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
            Anchor::Expr(kind) => Rule::Expr(self.expression(kind)?),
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
            enter: self.optional(C::Enter)?,
            returns: self.optional(C::Returns)?,
            base: self.optional(C::Base)?,
            owner: self.optional(C::Owner)?,
            hidden_in_head: self.flag("definition.hidden-in-head")?,
            positional_only: self.flag("definition.positional")?,
            is_async: self.flag("definition.async")?,
            property: self.flag("definition.property")?,
            element: self.number("definition.element")?,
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
        })
    }

    fn import(&mut self) -> Result<Rule, RuleError> {
        use Capture as C;
        let whole = self.required(C::Import)?;
        let module = self.required(C::ImportModule)?;
        if self.has(C::ImportGlob) {
            self.required(C::ImportGlob)?;
            return Ok(Rule::Glob { module });
        }
        Ok(Rule::Import(ImportRule {
            whole,
            name: self.required(C::ImportName)?,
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
        })
    }

    fn expression(&mut self, kind: ExprKind) -> Result<ExprRule, RuleError> {
        use Capture as C;
        let whole = self.required(C::Expr(kind))?;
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
            ExprKind::Wrap => ExprRule::Wrap {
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
    Member,
    Named,
    PathSegment,
    Ignore,
    Unbind,
    NoDefinition,
    Loop,
    Deferred,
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
            Capture::ImportName | Capture::ImportGlob => Self::Import,
            Capture::Reference => Self::Plain,
            Capture::ReferenceType => Self::PlainType,
            Capture::ReferenceMember => Self::Member,
            Capture::ReferenceNamed => Self::Named,
            Capture::PathSegment => Self::PathSegment,
            Capture::Ignore => Self::Ignore,
            Capture::Unbind => Self::Unbind,
            Capture::NoDefinition => Self::NoDefinition,
            Capture::Loop => Self::Loop,
            Capture::Deferred => Self::Deferred,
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

//! The facts of one file: scopes, declarations, imports, references, and the expressions that the
//! type layer reads. Only [`crate::assemble`] makes them, so every id and every span in them
//! belongs to the file that holds them.

use crate::capture::SelfForm;
use std::collections::{BTreeMap, HashMap, HashSet};

use scippy_model::DeclKind;

use crate::capture::{Packing, Receiver};
use crate::span::{Cover, Span};
use crate::syntax::BodyDigests;

/// A scope of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ScopeId(pub u32);

impl ScopeId {
    /// The scope of the whole file.
    pub(crate) const ROOT: ScopeId = ScopeId(0);
}

/// A declaration or an import of one file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LocalDef(pub u32);

/// A reference of one file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RefIndex(pub u32);

#[derive(Clone, Debug)]
pub struct Scope {
    pub span: Span,
    /// The part of the scope that its code reads, when it is smaller than the scope. The code
    /// outside it, such as the default values of a function, reads the parent scope.
    pub inner: Option<Span>,
    pub parent: Option<ScopeId>,
    pub hide_from_children: bool,
    pub members: bool,
    /// The code runs in the order of the text.
    pub in_order: bool,
    /// The code runs later than the code around it.
    pub deferred: bool,
    /// The names of the scope have no meaning on their own: code reaches them through a path or a
    /// value, such as the methods of a type.
    pub qualified: bool,
    /// Code inside the scope does not see the names of the scopes around it, as in a module.
    pub isolated: bool,
    /// Code inside the scope does not see the local names around it, as in a nested function.
    pub hides_locals: bool,
    /// The scope is a part of an expression.
    pub expression: bool,
}

/// The scopes of a file, sorted by start, then by end with the longest first. The first scope is
/// the whole file.
#[derive(Debug)]
pub struct Scopes(pub Vec<Scope>);

impl Scope {
    /// Where the names that the scope binds are visible.
    pub fn visible(&self) -> Span {
        self.inner.unwrap_or(self.span)
    }

    /// The code at `at` reads this scope.
    fn reads(&self, at: u32) -> bool {
        self.span.holds(at) && self.inner.is_none_or(|i| i.holds(at))
    }
}

impl Scopes {
    pub fn get(&self, id: ScopeId) -> &Scope {
        &self.0[id.0 as usize]
    }

    /// The scope and its parents, innermost first.
    pub fn chain(&self, from: ScopeId) -> impl Iterator<Item = ScopeId> + '_ {
        std::iter::successors(Some(from), |s| self.get(*s).parent)
    }

    /// The innermost scope that the code at `at` reads. The last scope that starts at or before
    /// `at` is that scope or lies inside it, so the search climbs from there.
    pub fn at(&self, at: u32) -> ScopeId {
        self.climb(at, |scope| scope.reads(at))
    }

    /// The innermost scope whose span holds the byte at `at`.
    pub(crate) fn span_at(&self, at: u32) -> ScopeId {
        self.climb(at, |scope| scope.span.holds(at))
    }

    fn climb(&self, at: u32, wanted: impl Fn(&Scope) -> bool) -> ScopeId {
        let after = self.0.partition_point(|s| s.span.start <= at);
        let last = ScopeId(after.saturating_sub(1) as u32);
        self.chain(last)
            .find(|s| wanted(self.get(*s)))
            .unwrap_or(ScopeId::ROOT)
    }

    /// The innermost scope that holds `extent` without being `extent`.
    pub fn enclosing(&self, extent: Span) -> ScopeId {
        self.enclosing_where(extent, |_| true)
    }

    fn enclosing_where(&self, extent: Span, wanted: impl Fn(&Scope) -> bool) -> ScopeId {
        self.chain(self.span_at(extent.start))
            .find(|s| {
                let scope = self.get(*s);
                scope.span.contains(extent) && scope.span != extent && wanted(scope)
            })
            .unwrap_or(ScopeId::ROOT)
    }
}

/// Where code can see a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Reach {
    /// Code inside `visible` sees the name. The pack gave the range when `explicit` is true, so
    /// a scope that hides its names from its children does not apply. In a scope that runs in
    /// the order of the text, code before `from` does not see the name, unless it lies in the
    /// loop `repeat` that binds the name, or in a scope that runs later.
    Lexical {
        visible: Span,
        explicit: bool,
        from: u32,
        repeat: Option<Span>,
    },
    /// Only a value that holds the name sees it: a field or a method.
    Member,
}

/// What the code writes about a name. The type layer follows these facts and nothing else.
#[derive(Clone, Debug, Default)]
pub struct Written {
    /// The annotation of a parameter, a variable, or a field.
    pub ty: Option<Span>,
    /// The written types of the positions of a tuple struct or a tuple variant.
    pub parts: Vec<Span>,
    /// The expressions that the code assigns to the name.
    pub values: Vec<Span>,
    /// The bound of the type that the name stands for, or one of its constraints.
    pub bounds: Vec<Span>,
    /// `for x in <iter>`: the name is an element of this expression.
    pub iter: Option<Span>,
    /// `with <enter> as x`: the name is what the context manager enters.
    pub enter: Option<Span>,
    /// The annotation of the return value of a function.
    pub returns: Option<Span>,
    /// The base-class expressions of a class.
    pub bases: Vec<Span>,
    /// The members of the bases count as those of the class itself, not one level below it.
    pub merged_bases: bool,
    /// The first parameter of a method holds the instance, or the class.
    pub receiver: Option<Receiver>,
    /// The parameter collects the extra arguments of a call.
    pub packing: Option<Packing>,
    /// The parameter is positional-only: a named argument never names it.
    pub positional_only: bool,
    pub is_async: bool,
    /// How the function takes its receiver. `None`: it takes none.
    pub takes: Option<SelfForm>,
    /// Reading the name calls the function.
    pub property: bool,
    /// `a, b = value`: the name is this element of the value.
    pub element: Option<usize>,
    /// The name is a part of a value that a pattern, a loop, or a closure takes apart.
    pub pattern: Option<Box<Pattern>>,
}

/// Where the value of a name in a pattern comes from, and the way from it to the name.
#[derive(Clone, Debug)]
pub struct Pattern {
    pub source: Source,
    pub steps: Vec<Step>,
}

#[derive(Clone, Copy, Debug)]
pub enum Source {
    /// An expression.
    Value(Span),
    /// A written type.
    Type(Span),
}

/// One step into a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// What a loop over the value yields.
    Element,
    /// A position of a tuple.
    Tuple(usize),
    /// A position of the type or the variant that the code at `head` names.
    Part { head: Span, index: usize },
    /// A field of the type or the variant that the code at `head` names.
    Field { head: Span, name: Span },
    /// A parameter of a closure that is an argument of the method at `member` of the value.
    Closure { member: Span, index: usize },
}

#[derive(Clone, Debug)]
pub struct Decl {
    pub kind: DeclKind,
    pub body: Option<Span>,
    /// The span that a summary of the declaration covers: the extent, and for a declaration with
    /// decorators, from the first decorator.
    pub summary: Span,
    /// The digests of the declaration. It has them when it has a body.
    pub digests: Option<BodyDigests>,
    /// The name is not visible in the head of the declaration: the part before the body.
    pub hidden_in_head: bool,
    /// Something outside the body builds the declaration: a decorator, or a metaclass. It can give
    /// a class a constructor that the code does not show.
    pub built: bool,
    /// The code gives it no name, so it is no declaration that a list or a symbol holds.
    pub unnamed: bool,
    pub written: Written,
}

#[derive(Clone, Debug)]
pub struct Import {
    /// The module path as written.
    pub module: String,
    /// The name that `from module import item` takes from the module.
    pub item: Option<String>,
    /// The code writes no name: the name of the binding comes from the target.
    pub named_by_target: bool,
}

#[derive(Clone, Debug)]
pub enum Binding {
    Declared(Decl),
    Imported(Import),
    /// The name stands for a module that has its own file. The code can give the path of the file.
    ModuleFile {
        path: Option<String>,
    },
}

/// The value namespace.
pub const VALUES: u8 = 0;
/// The type namespace.
pub const TYPES: u8 = 1;
/// The value and the type namespace.
pub const ANY: u8 = 2;
/// The fields of a type: only a value or a literal of the type reaches them.
pub const FIELDS: u8 = 3;
/// Labels: only a jump names them.
pub const LABELS: u8 = 4;

/// A reference in one namespace can name a declaration in the other one.
pub(crate) fn joins(reference: u8, declaration: u8) -> bool {
    if [reference, declaration]
        .iter()
        .any(|n| *n == FIELDS || *n == LABELS)
    {
        reference == declaration
    } else {
        reference == ANY || declaration == ANY || reference == declaration
    }
}

#[derive(Clone, Debug)]
pub struct Def {
    pub name: String,
    pub name_span: Span,
    pub extent: Span,
    pub scope: ScopeId,
    /// 0 is the value namespace, 1 the type namespace, 2 both (an import binding), 3 the fields.
    pub namespace: u8,
    /// The code marks the name as visible outside its module.
    pub public: bool,
    pub reach: Reach,
    /// Parts of the reach where later bindings have replaced this one.
    pub hidden: Vec<Span>,
    /// The binding is gone when the code of its scope has run.
    pub replaced: bool,
    /// The name of the type that the declaration is a member of, when it stands outside the body
    /// of that type.
    pub member_of: Option<Span>,
    pub binding: Binding,
}

impl Def {
    /// A reference in `namespace` can name the declaration. Unlike `joins`, a reference to
    /// either a value or a type finds a field too. Only a jump finds a label.
    pub(crate) fn meets(&self, namespace: u8) -> bool {
        self.namespace == namespace
            || [namespace, self.namespace].contains(&ANY)
                && ![namespace, self.namespace].contains(&LABELS)
    }

    pub fn decl(&self) -> Option<&Decl> {
        match &self.binding {
            Binding::Declared(d) => Some(d),
            Binding::Imported(_) | Binding::ModuleFile { .. } => None,
        }
    }

    pub fn written(&self) -> Option<&Written> {
        self.decl().map(|d| &d.written)
    }

    pub fn kind(&self) -> Option<DeclKind> {
        self.decl().map(|d| d.kind)
    }

    /// The name belongs to the code around it and not to a module or a type: a parameter, or a
    /// name with a visible range of its own.
    pub(crate) fn is_local(&self) -> bool {
        self.kind() == Some(DeclKind::Parameter)
            || matches!(self.reach, Reach::Lexical { explicit: true, .. })
    }

    pub(crate) fn is_type_parameter(&self) -> bool {
        self.kind() == Some(DeclKind::TypeParameter)
    }
}

/// How a reference names its target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefKind {
    Plain,
    /// The name after a dot, when the object is not known from the text.
    Member,
    /// `object.name`: `whole` is the span of the whole qualified name.
    Qualified {
        object: Span,
        whole: Span,
    },
    /// The name that an import takes: it names the imported item.
    ImportName {
        binding: LocalDef,
    },
    /// A call with a named argument: the name is a parameter of the callee.
    Named {
        callee: Span,
    },
    /// A field of the written type `of`, or a plain name when that type surely has no such
    /// member.
    Field {
        of: Span,
    },
    /// A segment of a module path. `prefix` is the path up to this segment.
    PathSegment {
        prefix: String,
        /// The import that holds the path, when the import holds a tree of paths.
        tree: Option<Span>,
    },
    /// The last name of a path such as `a::b`: the name in what `scope` names. Without a scope, the
    /// path starts at the packages.
    Scoped {
        scope: Option<Span>,
    },
}

/// A block that adds names to a type that the code declares elsewhere.
#[derive(Clone, Debug)]
pub struct Extension {
    /// The whole block.
    pub whole: Span,
    /// The part that holds the names. It is a scope.
    pub body: Span,
    pub ty: Span,
    /// The type as the name of the block writes it: `ty`, or the type without its arguments when
    /// these are just parameters of the block.
    pub named: Span,
    /// The interface that the block implements.
    pub interface: Option<Span>,
}

#[derive(Clone, Debug)]
pub struct Ref {
    pub span: Span,
    /// The name that the reference writes, read by the input side.
    pub name: String,
    /// 0 is the value namespace, 1 the type namespace, 2 either.
    pub namespace: u8,
    pub kind: RefKind,
}

/// A star import: it can bring every public name of a module.
#[derive(Clone, Debug)]
pub struct Glob {
    pub module: String,
    /// The span of the import.
    pub whole: Span,
    /// The code marks the import as visible outside its module.
    pub public: bool,
}

/// A test that shows the type of a name: inside `range`, the name has the type `ty`.
#[derive(Clone, Debug)]
pub struct Narrow {
    pub name: String,
    pub ty: Span,
    pub range: Span,
}

/// A type parameter of a function or a class: inside `range`, the name stands for its bound.
#[derive(Clone, Debug)]
pub struct TypeParam {
    pub name: String,
    pub bound: Span,
    pub range: Span,
}

/// An expression node that a pattern named. Plain names are references, not expressions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expr {
    Attr {
        head: Span,
        member: Span,
    },
    Call {
        head: Span,
    },
    Await {
        head: Span,
    },
    /// The value that a wrapper holds, which the code takes out or returns from the function.
    Try {
        head: Span,
    },
    Index {
        head: Span,
        args: Vec<Span>,
    },
    /// A part of a container, such as `items[1:]`.
    Slice {
        head: Span,
    },
    Wrap {
        head: Span,
    },
    /// A part of the container at `head` that does not write its type, such as a value or a key
    /// in a literal. Where a type is read, it is the type of that part: what an index of the
    /// container yields, or with `key` what a loop over it yields first.
    Element {
        head: Span,
        key: bool,
    },
    Union(Vec<Span>),
    Tuple(Vec<Span>),
    /// A value of the written type `ty`, such as a conversion.
    Cast {
        ty: Span,
    },
    /// A call of the name at `name` that has the value of `value` when the name is a built-in,
    /// and is a call like any other when the code declares the name.
    Builtin {
        name: Span,
        value: Box<Expr>,
    },
    /// A written container type with no name of its own.
    Container {
        class: String,
        args: Vec<Span>,
    },
    /// A string literal whose content is the span of the code that it holds, when the pack
    /// parsed that code as embedded facts.
    Str {
        content: Span,
    },
    None,
}

/// Everything that one file states.
#[derive(Debug)]
pub struct FileFacts {
    pub(crate) scopes: Scopes,
    pub(crate) defs: Vec<Def>,
    pub(crate) refs: Vec<Ref>,
    pub(crate) globs: Vec<Glob>,
    pub(crate) exprs: BTreeMap<Span, Expr>,
    pub(crate) literals: BTreeMap<Span, String>,
    pub(crate) narrows: Vec<Narrow>,
    pub(crate) type_params: Vec<TypeParam>,
    /// The loops, outermost only: their code can run again.
    pub(crate) loops: Vec<Span>,
    /// Code that a macro can change, in the order of the file.
    pub(crate) macro_reach: Vec<Span>,
    /// Spans of code that run later than their place in the text says.
    pub(crate) deferred: Vec<Span>,
    /// The module paths that the code imports: each segment of the path of an import statement.
    pub(crate) imported_paths: HashSet<String>,
    /// The names that the module lists as its exports, when it lists them in full.
    pub(crate) exports: Option<Vec<String>>,
    pub(crate) extensions: Vec<Extension>,
    /// The blocks whose type the file does not write, see `LinkedFacts::nameless_scopes`.
    pub(crate) nameless: Vec<Span>,
    /// The name that the file gives its unit.
    pub(crate) unit_name: Option<(Span, String)>,
    pub(crate) syntax_error: bool,
    /// The module can have any name: a mirror of a native module with names that are not read.
    pub(crate) open: bool,
    /// The starts of the names of a mirror that only some builds have.
    pub(crate) optional: HashSet<u32>,
    pub(crate) index: Index,
}

/// A reference that names a base class in the head of a class.
#[derive(Clone, Copy, Debug)]
pub struct BaseSite {
    pub class: LocalDef,
    /// The place of the base in the head, from 0.
    pub index: u32,
    /// The head writes type arguments after the base.
    pub arguments: bool,
}

/// Lookups that the resolver repeats.
#[derive(Debug, Default)]
pub struct Index {
    pub by_name: HashMap<String, Vec<LocalDef>>,
    /// The lexical declarations of each name, by the code that can see them.
    visible: HashMap<String, Cover<LocalDef>>,
    /// The declarations of each scope by name, without the imports. A member lookup reads one
    /// scope, and many scopes can declare a name.
    pub in_scope: HashMap<ScopeId, HashMap<String, Vec<LocalDef>>>,
    pub def_at: HashMap<Span, LocalDef>,
    /// The lexical declarations that are not imports, by the extent of the declaration.
    pub by_extent: HashMap<Span, LocalDef>,
    /// The parameters of each function, by the scope of the function.
    pub parameters: HashMap<ScopeId, Vec<LocalDef>>,
    /// The qualified references, by the span of the whole qualified name.
    pub qualified: HashMap<Span, RefIndex>,
    pub scope_by_span: HashMap<Span, ScopeId>,
    /// The references that name a base class in the head of a class, by span.
    pub bases: HashMap<Span, BaseSite>,
    pub ref_at: HashMap<Span, RefIndex>,
    /// The declaration whose body is the scope.
    pub owner_of: HashMap<ScopeId, LocalDef>,
    /// The star imports of each scope, by their place in the list of the file.
    pub globs_in: HashMap<ScopeId, Vec<usize>>,
    /// The extension whose whole block, or whose body, is the scope.
    pub extension_of: HashMap<ScopeId, usize>,
}

impl FileFacts {
    pub fn def(&self, id: LocalDef) -> &Def {
        &self.defs[id.0 as usize]
    }

    pub fn scope(&self, id: ScopeId) -> &Scope {
        self.scopes.get(id)
    }

    pub fn reference(&self, id: RefIndex) -> &Ref {
        &self.refs[id.0 as usize]
    }

    pub fn def_ids(&self) -> impl Iterator<Item = LocalDef> + use<> {
        (0..self.defs.len() as u32).map(LocalDef)
    }

    pub fn ref_ids(&self) -> impl Iterator<Item = RefIndex> + use<> {
        (0..self.refs.len() as u32).map(RefIndex)
    }

    pub fn reference_count(&self) -> usize {
        self.refs.len()
    }

    /// Give the binding another name: the one that the target of its import gives it. Only an
    /// import gets one, so the names of the declarations of each scope do not change.
    pub(crate) fn rename(&mut self, id: LocalDef, name: String) {
        let old = std::mem::replace(&mut self.defs[id.0 as usize].name, name.clone());
        if let Some(named) = self.index.by_name.get_mut(&old) {
            named.retain(|d| *d != id);
        }
        let named = self.index.by_name.entry(name.clone()).or_default();
        named.insert(named.partition_point(|d| *d < id), id);
        self.index_visible(&old);
        self.index_visible(&name);
    }

    /// Index the lexical declarations of `name` by their visible ranges, for `defs_visible`. It
    /// must run again when the declarations of the name change.
    pub(crate) fn index_visible(&mut self, name: &str) {
        let named = self.index.by_name.get(name).into_iter().flatten();
        let seen = named.filter_map(|id| match self.def(*id).reach {
            Reach::Lexical { visible, .. } => Some((visible, *id)),
            Reach::Member => None,
        });
        let cover = Cover::new(seen);
        self.index.visible.insert(name.to_owned(), cover);
    }

    /// The code of the file has a syntax error, so the facts can miss names.
    pub fn has_syntax_error(&self) -> bool {
        self.syntax_error
    }

    pub fn scope_at(&self, at: u32) -> ScopeId {
        self.scopes.at(at)
    }

    /// The scope that opens at exactly `span`, such as the body of a class.
    pub fn scope_of_extent(&self, span: Span) -> Option<ScopeId> {
        self.index.scope_by_span.get(&span).copied()
    }

    /// The scope and its parents, innermost first.
    pub fn scope_chain(&self, from: ScopeId) -> impl Iterator<Item = ScopeId> + '_ {
        self.scopes.chain(from)
    }

    pub fn defs_named(&self, name: &str) -> &[LocalDef] {
        self.index.by_name.get(name).map_or(&[], Vec::as_slice)
    }

    /// The lexical declarations of `name` whose visible range holds `at`, in file order.
    pub(crate) fn defs_visible(&self, name: &str, at: u32) -> Vec<LocalDef> {
        let cover = self.index.visible.get(name);
        cover.map_or_else(Vec::new, |c| c.holding(at))
    }

    /// The declarations of `name` in `scope`. Imports are not among them.
    pub fn declared_in(&self, scope: ScopeId, name: &str) -> &[LocalDef] {
        let names = self.index.in_scope.get(&scope);
        names.and_then(|n| n.get(name)).map_or(&[], Vec::as_slice)
    }

    pub fn ref_at(&self, span: Span) -> Option<RefIndex> {
        self.index.ref_at.get(&span).copied()
    }

    /// The name that the facts store for a reference span.
    pub fn name_at(&self, span: Span) -> Option<&str> {
        self.ref_at(span).map(|r| self.reference(r).name.as_str())
    }
}

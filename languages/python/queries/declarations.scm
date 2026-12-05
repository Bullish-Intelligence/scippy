; Declarations and import sites of Python.
;
; `@name` marks the identifier. `@definition.<kind>` marks the whole declaration.
; The patterns follow the binding rules of the Stack Graphs Python crate:
; each identifier that the rules define as a definition has one pattern here.
; Names in import statements are bindings, not declarations. The rules define them, and
; the reconciler replaces them with the final definition.

(function_definition
  name: (identifier) @name) @definition.function

(class_definition
  name: (identifier) @name) @definition.class

; The decorated definition: it starts at the first decorator. A summary of a function or a class
; covers the decorators. The extent of the declaration does not, and the resolver reads that.
(decorated_definition
  definition: [
    (function_definition)
    (class_definition)
  ] @decorated.definition) @decorated

; Names that code binds with an assignment, a loop, a `with`, an `except`, or a walrus.
(pattern/identifier) @name @definition.variable

; The name of an assignment expression: the `n` in `(n := f())`.
(named_expression
  name: (identifier) @name @definition.variable)

; A type alias: `type Name = value` and `type Name[T] = value`.
(type_alias_statement
  . (type [
    (identifier) @name
    (generic_type . (identifier) @name)
  ])) @definition.type

; The type parameters of a class, a function, and a type alias: the `T` in `class C[T: Base]`.
; The bound is no declaration.
(class_definition
  type_parameters: (type_parameter
    (type [
      (identifier) @name
      (constrained_type . (type (identifier) @name))
      (splat_type (identifier) @name)
    ]) @definition.typeparameter))
(function_definition
  type_parameters: (type_parameter
    (type [
      (identifier) @name
      (constrained_type . (type (identifier) @name))
      (splat_type (identifier) @name)
    ]) @definition.typeparameter))
(type_alias_statement
  . (type (generic_type (type_parameter
    (type [
      (identifier) @name
      (constrained_type . (type (identifier) @name))
      (splat_type (identifier) @name)
    ]) @definition.typeparameter))))

; Names that a pattern binds. A `with` item binds the name of `as`. A `case` binds a capture
; (`case x:`, `case [x, *rest]:`, `case {"k": v, **kw}:`) and the name of `as`.
; The name of a keyword pattern, as `x` in `case Point(x=0):`, is no binding.
(as_pattern
  alias: (as_pattern_target (identifier) @name @definition.variable))
(as_pattern
  (case_pattern)
  (identifier) @name @definition.variable .)
(splat_pattern
  (identifier) @name @definition.variable)

; A star target: the `rest` in `first, *rest = value`.
(pattern/list_splat_pattern
  (identifier) @name @definition.variable)

; A tuple or list target of `with`: the `a` and `b` in `with f() as (a, b):`.
; The grammar reads the target as an expression. The names can sit in a nested tuple or list,
; or after a star.
(as_pattern
  alias: (as_pattern_target [
    (tuple [
      (identifier) @name @definition.variable
      (list_splat (identifier) @name @definition.variable)
      (tuple [
        (identifier) @name @definition.variable
        (list_splat (identifier) @name @definition.variable)
      ])
      (list [
        (identifier) @name @definition.variable
        (list_splat (identifier) @name @definition.variable)
      ])
    ])
    (list [
      (identifier) @name @definition.variable
      (list_splat (identifier) @name @definition.variable)
      (tuple [
        (identifier) @name @definition.variable
        (list_splat (identifier) @name @definition.variable)
      ])
      (list [
        (identifier) @name @definition.variable
        (list_splat (identifier) @name @definition.variable)
      ])
    ])
  ]))
[
  (case_pattern (dotted_name . (identifier) @name @definition.variable .))
  (union_pattern (dotted_name . (identifier) @name @definition.variable .))
  (keyword_pattern (dotted_name . (identifier) @name @definition.variable .))
]

; Instance attributes that a method binds: `self.x = value`.
(pattern/attribute
  object: (identifier) @receiver
  attribute: (identifier) @name @definition.field
  (#eq? @receiver "self"))

; Annotated declarations of a member: `x: T` and `x: T = v` in a class body, and `self.x: T = v`
; in a method. The name token is the same token as the declaration `@name`.
(assignment
  left: (identifier) @annotated
  type: (type))
(assignment
  left: (attribute
    object: (identifier) @receiver
    attribute: (identifier) @annotated)
  type: (type)
  (#eq? @receiver "self"))

; Parameters.
(parameter/identifier) @name @definition.parameter
(parameter/default_parameter
  name: (identifier) @name @definition.parameter)
(parameter/typed_default_parameter
  name: (identifier) @name @definition.parameter)
(parameter/typed_parameter
  . (identifier) @name @definition.parameter)
(parameter/typed_parameter
  . (list_splat_pattern (identifier) @name @definition.parameter))
(parameter/typed_parameter
  . (dictionary_splat_pattern (identifier) @name @definition.parameter))
(parameter/list_splat_pattern
  (identifier) @name @definition.parameter)
(parameter/dictionary_splat_pattern
  (identifier) @name @definition.parameter)

; The module of the document. The binding rules define it at the start of the root node.
(module) @module

; Module names in an import statement: `a` and `b` in `import a.b`, `import a.b as c`,
; and `from a.b import x`. Each one names a module.
(import_statement
  name: (dotted_name (identifier) @import))
(import_statement
  name: (aliased_import name: (dotted_name (identifier) @import)))
(import_from_statement
  module_name: (dotted_name (identifier) @import))
(import_from_statement
  module_name: (relative_import (dotted_name (identifier) @import)))

; Imported names: `from m import a` and `from m import a as b`.
(import_from_statement
  name: (dotted_name (identifier) @import))
(import_from_statement
  name: (aliased_import name: (dotted_name (identifier) @import)))

; Members of a value: the `x` in `a.x`. The path of such a reference passes the definition of the
; object `a`. Every other name is a plain name. The reconciler applies a stricter
; nearest-binding rule to a plain name.
(attribute
  attribute: (identifier) @member)

; Members of a name in a pattern: the `RED` in `case Color.RED:` and the `x` in `case Point(x=0):`.
; The first name of a dotted name is a plain name.
[
  (class_pattern . (dotted_name . (identifier) (identifier) @member))
  (case_pattern (dotted_name . (identifier) (identifier) @member))
  (union_pattern (dotted_name . (identifier) (identifier) @member))
  (keyword_pattern (dotted_name . (identifier) (identifier) @member))
  (dict_pattern key: (dotted_name . (identifier) (identifier) @member))
  (class_pattern
    (case_pattern (keyword_pattern . (identifier) @member)))
]

; Keyword argument names: the `x` in `f(x=1)`. The name is a reference to a parameter of the
; callee. The path of the reference starts at the callee, so the reconciler treats it like a member.
(call
  arguments: (argument_list
    (keyword_argument
      name: (identifier) @keyword)))

; Base classes in the header of a class: `Base`, `pkg.Base`, `Base[T]`, and `pkg.Base[T]`.
; The identifier is also a plain reference or a member, so the reconciler resolves it.
(class_definition
  superclasses: (argument_list
    [(identifier) @supertype
     (attribute attribute: (identifier) @supertype)
     (subscript value: (identifier) @supertype @supertype.arguments)
     (subscript value: (attribute attribute: (identifier) @supertype @supertype.arguments))]))

; The object of a member: `self` in `self.x`, `Request` in `Request.x`, `super()` in `super().x`.
; The extractor keeps the members of the own object of a method (the first parameter, or `super()`).
(attribute
  object: (_) @own.object
  attribute: (identifier) @own.member)

; A lambda holds its parameters. It has no name, so it is an anonymous scope.
(lambda) @scope

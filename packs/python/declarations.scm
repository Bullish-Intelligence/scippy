; Declarations and plain references.
; `@definition.<kind>` marks the whole declaration, and `@name` marks its identifier.

; A function or a class is not bound yet in its own head: its annotations, defaults, and bases.
((function_definition name: (identifier) @name body: (_) @body) @definition.function
  (#set! definition.hidden-in-head "true"))
((class_definition name: (identifier) @name body: (_) @body) @definition.class
  (#set! definition.hidden-in-head "true"))

; A declaration with decorators: a summary of it starts at the first decorator.
(decorated_definition
  definition: [
    (function_definition)
    (class_definition)
  ] @decorated.definition) @decorated

; Names that code binds: assignment, loop, with, except, walrus.
(pattern/identifier) @name @definition.variable
((named_expression name: (identifier) @name @definition.variable)
  (#set! definition.outward "true"))
(as_pattern alias: (as_pattern_target (identifier) @name @definition.variable))
; A target that holds several names: `with f() as (host, port)`.
(as_pattern alias: (as_pattern_target) @binds)
(splat_pattern (identifier) @name @definition.variable)
(pattern/list_splat_pattern (identifier) @name @definition.variable)

; Type parameters: class C[T], def f[T](), type A[T] = ...
(class_definition type_parameters: (type_parameter
  (type [(identifier) @name (constrained_type . (type (identifier) @name)) (splat_type (identifier) @name)]) @definition.type_parameter)) @visible
(function_definition type_parameters: (type_parameter
  (type [(identifier) @name (constrained_type . (type (identifier) @name)) (splat_type (identifier) @name)]) @definition.type_parameter)) @visible

; Members that a method declares through its receiver: the first parameter of the method, under
; any name. The engine checks that the identifier names the receiver.
(pattern/attribute
  object: (identifier) @owner
  attribute: (identifier) @name @definition.field)

; Parameters.
(parameter/identifier) @name @definition.parameter
(parameter/default_parameter name: (identifier) @name @definition.parameter)
(parameter/typed_default_parameter name: (identifier) @name @definition.parameter)
(parameter/typed_parameter . (identifier) @name @definition.parameter)
; A parameter that collects the extra arguments of a call. A named argument never names it.
((parameter/list_splat_pattern (identifier) @name @definition.parameter)
  (#set! definition.packing "positional"))
((parameter/dictionary_splat_pattern (identifier) @name @definition.parameter)
  (#set! definition.packing "keyword"))

; References: every identifier is one, unless a more specific pattern says otherwise.
(identifier) @reference
(attribute attribute: (identifier) @reference.member)
(keyword_argument name: (identifier) @ignore)

; A parameter before the marker of the positional-only parameters. A named argument never names it.
((parameters
    [(identifier) @name @definition.parameter
     (default_parameter name: (identifier) @name @definition.parameter)
     (typed_parameter . (identifier) @name @definition.parameter)
     (typed_default_parameter name: (identifier) @name @definition.parameter)]
    (positional_separator))
  (#set! definition.positional "true"))

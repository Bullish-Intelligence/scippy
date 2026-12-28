; Scopes. The items of a scope see each other in any order.
(source_file) @scope
(block) @scope
(match_arm) @scope

; Parameters belong to the function, and the body reads them. A function inside a function does not
; see the variables around it.
((function_item body: (_) @scope.inner) @scope
  (#set! scope.hides-locals "true"))
((function_signature_item) @scope
  (#set! scope.hides-locals "true"))
((closure_expression) @scope
  (#set! scope.deferred "true"))

; A module does not see the names around it.
((mod_item body: (_) @scope)
  (#set! scope.isolated "true"))

; The parts of a type have a meaning only after the type: `Shape::Circle`, `shape.name`.
(struct_item) @scope
(union_item) @scope
(enum_item) @scope
(trait_item) @scope
(impl_item) @scope
((struct_item body: (field_declaration_list) @scope)
  (#set! scope.qualified "true"))
((union_item body: (_) @scope)
  (#set! scope.qualified "true"))
((enum_item body: (_) @scope)
  (#set! scope.qualified "true"))
((enum_variant body: (field_declaration_list) @scope)
  (#set! scope.qualified "true"))
((trait_item body: (_) @scope)
  (#set! scope.qualified "true"))
((impl_item body: (_) @scope)
  (#set! scope.qualified "true"))

; An `impl` block adds parts to a type.
(impl_item !trait type: (_) @extension.type body: (_) @extension.body) @extension
(impl_item
  trait: (_) @extension.interface
  type: (_) @extension.type
  body: (_) @extension.body) @extension

; An inherent `impl` block whose type arguments are just its own parameters is for every form of
; the type, and its names stand under the type without them: `Stack#push()` in `impl<T> Stack<T>`.
(impl_item
  !trait
  type_parameters: (type_parameters (_ name: (_) @extension.parameter))) @extension.block
((impl_item
  !trait
  type: (generic_type
    type: (_) @extension.base
    type_arguments: (type_arguments (_) @extension.argument))) @extension.block
  (#set! extension.elided "'_"))

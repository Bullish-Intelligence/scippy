; The types that the code writes, and the values whose types it gives.

(parameter pattern: (identifier) @name @definition.parameter type: (_) @type)
(parameter pattern: (mut_pattern (identifier) @name @definition.parameter) type: (_) @type)
(let_declaration pattern: (identifier) @name @definition.variable type: (_) @type)
(let_declaration pattern: (identifier) @name @definition.variable !type value: (_) @value)

(function_item name: (identifier) @name return_type: (_) @returns) @definition.function
(function_signature_item name: (identifier) @name return_type: (_) @returns) @definition.function
((function_item (function_modifiers "async") name: (identifier) @name) @definition.function
  (#set! definition.async "true"))

; The default of a generic parameter.
(type_parameter name: (type_identifier) @name default_type: (_) @part) @definition.type_parameter

; Values.
(reference_expression value: (_) @expr.head) @expr.wrap
(parenthesized_expression (_) @expr.head) @expr.wrap
(try_expression (_) @expr.head) @expr.try
(await_expression . (_) @expr.head) @expr.await
(call_expression function: (_) @expr.head) @expr.call
(generic_function function: (_) @expr.head) @expr.wrap
(struct_expression name: (_) @expr.head) @expr.cast

; Written types. A generic type is in the paths.
(reference_type type: (_) @expr.head) @expr.wrap
(dynamic_type trait: (_) @expr.head) @expr.wrap
(abstract_type trait: (_) @expr.head) @expr.wrap

; Tuples, slices, and what an index or an `impl Iterator<Item = T>` holds.
(tuple_type (_) @expr.arg) @expr.tuple
(tuple_expression (_) @expr.arg) @expr.tuple
(field_expression value: (_) @expr.head field: (integer_literal) @expr.member) @expr.attr
((array_type element: (_) @expr.arg) @expr.index (#set! expr.class "slice"))
(index_expression . (_) @expr.head (_) @expr.arg) @expr.index
; What the code shows to be a position: a number, a cast, and arithmetic with a number.
((integer_literal) @expr.index (#set! expr.class "usize"))
(type_cast_expression type: (_) @expr.head) @expr.cast
((binary_expression operator: ["+" "-" "*" "/" "%"] right: (integer_literal)) @expr.index
  (#set! expr.class "usize"))
((generic_type type: (type_identifier) @expr.head
   type_arguments: (type_arguments (type_binding name: (type_identifier) @_item type: (_) @expr.arg))) @expr.index
  (#eq? @_item "Item"))

; The types of the positions of a tuple struct and of a tuple variant.
((enum_variant name: (identifier) @name body: (ordered_field_declaration_list type: (_) @part)) @definition.field
  (#set! definition.namespace "any"))
((struct_item name: (type_identifier) @name body: (ordered_field_declaration_list type: (_) @part)) @definition.class
  (#set! definition.namespace "any"))

; How a method takes its receiver. A function with no receiver is no method.
([(function_item name: (identifier) @name parameters: (parameters (self_parameter)))
  (function_signature_item name: (identifier) @name parameters: (parameters (self_parameter)))]
  @definition.function (#set! definition.takes "value"))
([(function_item name: (identifier) @name parameters: (parameters (self_parameter "&")))
  (function_signature_item name: (identifier) @name parameters: (parameters (self_parameter "&")))]
  @definition.function (#set! definition.takes "ref"))
([(function_item name: (identifier) @name
    parameters: (parameters (self_parameter "&" (mutable_specifier))))
  (function_signature_item name: (identifier) @name
    parameters: (parameters (self_parameter "&" (mutable_specifier))))]
  @definition.function (#set! definition.takes "mut"))
([(function_item name: (identifier) @name parameters: (parameters (parameter pattern: (self))))
  (function_signature_item name: (identifier) @name
    parameters: (parameters (parameter pattern: (self))))]
  @definition.function (#set! definition.takes "other"))

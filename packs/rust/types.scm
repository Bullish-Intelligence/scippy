; The types that the code writes, and the values whose types it gives.

(parameter pattern: (identifier) @name @definition.parameter type: (_) @type)
(parameter pattern: (mut_pattern (identifier) @name @definition.parameter) type: (_) @type)
(let_declaration pattern: (identifier) @name @definition.variable type: (_) @type)
(let_declaration pattern: (identifier) @name @definition.variable !type value: (_) @value)

(function_item name: (identifier) @name return_type: (_) @returns) @definition.function
(function_signature_item name: (identifier) @name return_type: (_) @returns) @definition.function
((function_item (function_modifiers "async") name: (identifier) @name) @definition.function
  (#set! definition.async "true"))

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

; Declarations.
((function_item name: (identifier) @name body: (_) @body) @definition.function)
((struct_item name: (type_identifier) @name) @definition.class)
((let_declaration pattern: (identifier) @name value: (_) @value) @definition.variable)
(let_declaration pattern: (identifier) @name @definition.variable)
(parameter pattern: (identifier) @name @definition.parameter)

; References: every identifier and type name, unless a more specific pattern says otherwise.
(identifier) @reference
(type_identifier) @reference.type

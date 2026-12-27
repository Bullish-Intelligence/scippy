; Declarations and plain references.
((function_declaration name: (identifier) @name body: (_) @body) @definition.function
  (#not-eq? @name "_"))
((function_declaration name: (identifier) @name !body) @definition.function
  (#not-eq? @name "_"))

; A method is a member of the type of its receiver, which can stand in another file of the
; package. No scope reaches it by its name.
((method_declaration
  receiver: (parameter_list (parameter_declaration
    type: [
      (type_identifier) @member-of
      (generic_type type: (type_identifier) @member-of)
      (pointer_type [(type_identifier) @member-of (generic_type type: (type_identifier) @member-of)])
    ]))
  name: (field_identifier) @name body: (_) @body) @definition.function
  (#set! definition.namespace "field")
  (#not-eq? @name "_"))
((method_elem name: (field_identifier) @name) @definition.function
  (#set! definition.namespace "field")
  (#not-eq? @name "_"))

; Types. A defined type that is no struct or interface can have methods, and an index and a loop
; read its values as the type that it is written as.
((type_spec name: (type_identifier) @name type: (struct_type) @body) @definition.class
  (#set! definition.namespace "any")
  (#not-eq? @name "_"))
((type_spec name: (type_identifier) @name type: (interface_type) @body) @definition.interface
  (#set! definition.namespace "any")
  (#not-eq? @name "_"))
((type_spec name: (type_identifier) @name type: [
    (type_identifier) (qualified_type) (generic_type) (pointer_type) (array_type) (slice_type)
    (map_type) (channel_type) (function_type) (parenthesized_type)] @body @type) @definition.class
  (#set! definition.namespace "any")
  (#not-eq? @name "_"))
((type_alias name: (type_identifier) @name type: (_) @type) @definition.type_alias
  (#set! definition.namespace "any")
  (#not-eq? @name "_"))

; A struct or interface type that is written where it is used has no name. Its members are its
; own, and a value of it has them.
([
  (composite_literal type: [(struct_type "struct" @name) (interface_type "interface" @name)] @definition.class @body)
  (slice_type element: [(struct_type "struct" @name) (interface_type "interface" @name)] @definition.class @body)
  (array_type element: [(struct_type "struct" @name) (interface_type "interface" @name)] @definition.class @body)
  (implicit_length_array_type element: [(struct_type "struct" @name) (interface_type "interface" @name)] @definition.class @body)
  (map_type key: [(struct_type "struct" @name) (interface_type "interface" @name)] @definition.class @body)
  (map_type value: [(struct_type "struct" @name) (interface_type "interface" @name)] @definition.class @body)
  (channel_type value: [(struct_type "struct" @name) (interface_type "interface" @name)] @definition.class @body)
  (pointer_type [(struct_type "struct" @name) (interface_type "interface" @name)] @definition.class @body)
  (var_spec type: [(struct_type "struct" @name) (interface_type "interface" @name)] @definition.class @body)
  (parameter_declaration type: [(struct_type "struct" @name) (interface_type "interface" @name)] @definition.class @body)
  (field_declaration type: [(struct_type "struct" @name) (interface_type "interface" @name)] @definition.class @body)
  (type_assertion_expression type: [(struct_type "struct" @name) (interface_type "interface" @name)] @definition.class @body)
  (variadic_parameter_declaration type: [(struct_type "struct" @name) (interface_type "interface" @name)] @definition.class @body)
]
  (#set! definition.unnamed "true")
  (#set! definition.namespace "type"))

; Fields. An embedded field has the name of its type and declares and names it at once.
((field_declaration name: (field_identifier) @name type: (_) @type) @definition.field
  (#not-eq? @name "_"))
((field_declaration !name type: [
    (type_identifier) @name @type
    (qualified_type name: (type_identifier) @name) @type
    (generic_type type: (type_identifier) @name) @type
    (generic_type type: (qualified_type name: (type_identifier) @name)) @type
  ]) @definition.field
  (#set! definition.also-reference "true")
  (#not-eq? @name "_"))

; Embedded types of structs and interfaces bring their members.
((type_spec name: (type_identifier) @name type: (struct_type (field_declaration_list
  (field_declaration !name type: [(type_identifier) (qualified_type) (generic_type)] @base)))) @definition.class
  (#not-eq? @name "_"))
((type_spec name: (type_identifier) @name type: (interface_type
  (type_elem . [(type_identifier) (qualified_type) (generic_type)] @base .))) @definition.interface
  (#not-eq? @name "_"))

; Constants and variables. A name "_" declares nothing.
((const_spec name: (identifier) @name @definition.variable)
  (#not-eq? @name "_"))
((var_spec name: (identifier) @name @definition.variable)
  (#not-eq? @name "_"))
; `a, err := f()` declares only the names that are new in the scope.
((short_var_declaration left: (expression_list (identifier) @name @definition.variable))
  (#set! definition.redeclares "true")
  (#not-eq? @name "_"))
((range_clause left: (expression_list (identifier) @name @definition.variable) ":=")
  (#not-eq? @name "_"))
((receive_statement left: (expression_list (identifier) @name @definition.variable) ":=")
  (#set! definition.redeclares "true")
  (#not-eq? @name "_"))
((type_switch_statement alias: (expression_list (identifier) @name @definition.variable))
  (#not-eq? @name "_"))

; A local variable is bound only after its declaration: `x := x + 1` reads the outer `x`.
((statement_list (short_var_declaration
  left: (expression_list (identifier) @name @definition.variable)) @visible.after)
  (#not-eq? @name "_"))
((statement_list (var_declaration
  (var_spec name: (identifier) @name @definition.variable) @visible.after))
  (#not-eq? @name "_"))

; Parameters, receivers and named results.
((parameter_declaration name: (identifier) @name @definition.parameter)
  (#not-eq? @name "_"))
((variadic_parameter_declaration name: (identifier) @name @definition.parameter)
  (#not-eq? @name "_"))

; The scope of a receiver, a parameter and a named result is the body: the types of the signature
; do not see them.
((_ receiver: (parameter_list (parameter_declaration name: (identifier) @name @definition.parameter))
  body: (block) @visible)
  (#not-eq? @name "_"))
((_ parameters: (parameter_list [
    (parameter_declaration name: (identifier) @name @definition.parameter)
    (variadic_parameter_declaration name: (identifier) @name @definition.parameter)])
  body: (block) @visible)
  (#not-eq? @name "_"))
((_ result: (parameter_list (parameter_declaration name: (identifier) @name @definition.parameter))
  body: (block) @visible)
  (#not-eq? @name "_"))

; Type parameters, and those that a generic receiver declares: func (s *Stack[T]) Push(v T).
((type_parameter_declaration name: (identifier) @name @definition.type_parameter)
  (#set! definition.namespace "any")
  (#not-eq? @name "_"))
((method_declaration receiver: (parameter_list (parameter_declaration type: [
    (generic_type type_arguments: (type_arguments (type_elem (type_identifier) @name @definition.type_parameter)))
    (pointer_type (generic_type type_arguments: (type_arguments (type_elem (type_identifier) @name @definition.type_parameter))))
  ])))
  (#set! definition.namespace "any")
  (#not-eq? @name "_"))

; References.
(identifier) @reference
(type_identifier) @reference.type
((identifier) @ignore (#eq? @ignore "_"))
((type_identifier) @ignore (#eq? @ignore "_"))
(import_spec name: (package_identifier) @ignore)

; The grammar reads `fs[i](x)`, a call of an element of a list of functions, as a conversion
; to a generic type. Both names can be a value or a type.
(type_conversion_expression type: (generic_type type: (type_identifier) @reference.any))
(type_conversion_expression type: (generic_type
  type_arguments: (type_arguments (type_elem (type_identifier) @reference.any))))

; a.b and pkg.T
(selector_expression
  operand: (_) @reference.object
  field: (field_identifier) @reference.member) @reference.qualified
(qualified_type
  package: (package_identifier) @reference.object
  name: (type_identifier) @reference.member) @reference.qualified
(qualified_type package: (package_identifier) @reference)

; The key of a composite literal of a struct is a field of its type. A key of another type,
; such as a map, is a plain name. An element can elide its type: the element type of the slice,
; array or map is then the type of its keys.
(composite_literal type: (_) @reference.of
  body: (literal_value (keyed_element . (literal_element (identifier) @reference.field))))
(composite_literal
  type: [(slice_type element: (_) @reference.of) (array_type element: (_) @reference.of)
    (implicit_length_array_type element: (_) @reference.of)]
  body: (literal_value [
    (literal_element (literal_value (keyed_element . (literal_element (identifier) @reference.field))))
    (keyed_element (literal_element) . (literal_element (literal_value
      (keyed_element . (literal_element (identifier) @reference.field)))))
  ]))
(composite_literal
  type: (map_type key: (_) @reference.of)
  body: (literal_value (keyed_element . (literal_element (literal_value
    (keyed_element . (literal_element (identifier) @reference.field)))))))
(composite_literal
  type: (map_type value: (_) @reference.of)
  body: (literal_value (keyed_element (literal_element) . (literal_element (literal_value
    (keyed_element . (literal_element (identifier) @reference.field)))))))
; The type that an elided literal has stands elsewhere, such as in the declaration of a named
; slice. Its keys get no target.
(composite_literal
  type: [(type_identifier) (qualified_type) (generic_type)]
  body: (literal_value [
    (literal_element (literal_value (keyed_element . (literal_element (identifier) @reference.field))) @reference.of)
    (keyed_element (literal_element) . (literal_element (literal_value
      (keyed_element . (literal_element (identifier) @reference.field))) @reference.of))
  ]))
; Two levels down, the type is not followed either.
(literal_value [(literal_element (literal_value [(literal_element (literal_value (keyed_element . (literal_element (identifier) @reference.field))) @reference.of) (keyed_element (literal_element (literal_value (keyed_element . (literal_element (identifier) @reference.field))) @reference.of))])) (keyed_element (literal_element (literal_value [(literal_element (literal_value (keyed_element . (literal_element (identifier) @reference.field))) @reference.of) (keyed_element (literal_element (literal_value (keyed_element . (literal_element (identifier) @reference.field))) @reference.of))])))])

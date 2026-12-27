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
  (type_case [(struct_type "struct" @name) (interface_type "interface" @name)] @definition.class @body)
  (type_elem [(struct_type "struct" @name) (interface_type "interface" @name)] @definition.class @body)
  (function_declaration result: [(struct_type "struct" @name) (interface_type "interface" @name)] @definition.class @body)
  (method_declaration result: [(struct_type "struct" @name) (interface_type "interface" @name)] @definition.class @body)
  (func_literal result: [(struct_type "struct" @name) (interface_type "interface" @name)] @definition.class @body)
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
; An interface has the methods of the interfaces that it embeds as its own, at no depth below it.
((type_spec name: (type_identifier) @name type: (interface_type
  (type_elem . [(type_identifier) (qualified_type) (generic_type) (interface_type)] @base .))) @definition.interface
  (#set! definition.bases "merged")
  (#not-eq? @name "_"))

; Constants and variables. A name "_" declares nothing. The grammar gives only the first name of a
; constant the field `name`, so the patterns take each name that stands in the spec itself.
((const_spec (identifier) @name @definition.variable)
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
; The name of a type switch is new in each clause: the switched value can be an outer name of
; the same text.
((type_switch_statement
  alias: (expression_list (identifier) @name @definition.variable)
  value: (_) @visible.after)
  (#not-eq? @name "_"))

; A local variable or constant is bound only after its declaration: `x := x + 1` reads the
; outer `x`, and so does the right side of `a, b := b, a`, also in the header of a statement.
((short_var_declaration
  left: (expression_list (identifier) @name @definition.variable)) @visible.after
  (#not-eq? @name "_"))
((receive_statement
  left: (expression_list (identifier) @name @definition.variable) ":=") @visible.after
  (#not-eq? @name "_"))
((range_clause left: (expression_list (identifier) @name @definition.variable) ":=") @visible.after
  (#not-eq? @name "_"))
; A `var` or `const` at the top of a file is bound everywhere, so only those in a body count.
([(statement_list (const_declaration
    (const_spec (identifier) @name @definition.variable) @visible.after))
  (labeled_statement (const_declaration
    (const_spec (identifier) @name @definition.variable) @visible.after))]
  (#not-eq? @name "_"))
([(statement_list (var_declaration [
    (var_spec name: (identifier) @name @definition.variable) @visible.after
    (var_spec_list (var_spec name: (identifier) @name @definition.variable) @visible.after)]))
  (labeled_statement (var_declaration [
    (var_spec name: (identifier) @name @definition.variable) @visible.after
    (var_spec_list (var_spec name: (identifier) @name @definition.variable) @visible.after)]))]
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

; A signature with no body, such as a function type, has names that nothing sees: in
; `func(labels labels.Labels)` the type names the package.
([(function_type parameters: (parameter_list [
    (parameter_declaration name: (identifier) @name @definition.parameter @visible)
    (variadic_parameter_declaration name: (identifier) @name @definition.parameter @visible)]))
  (function_type result: (parameter_list
    (parameter_declaration name: (identifier) @name @definition.parameter @visible)))
  (method_elem parameters: (parameter_list [
    (parameter_declaration name: (identifier) @name @definition.parameter @visible)
    (variadic_parameter_declaration name: (identifier) @name @definition.parameter @visible)]))
  (method_elem result: (parameter_list
    (parameter_declaration name: (identifier) @name @definition.parameter @visible)))]
  (#not-eq? @name "_"))
((function_declaration !body parameters: (parameter_list [
    (parameter_declaration name: (identifier) @name @definition.parameter @visible)
    (variadic_parameter_declaration name: (identifier) @name @definition.parameter @visible)]))
  (#not-eq? @name "_"))

; Type parameters, and those that a generic receiver declares: func (s *Stack[T]) Push(v T).
((type_parameter_declaration name: (identifier) @name @definition.type_parameter)
  (#set! definition.namespace "any")
  (#not-eq? @name "_"))
; A value of a type parameter has the methods of its constraint. `any` and `comparable` have
; none. A result that names such a type parameter has no known type.
((function_declaration
  type_parameters: (type_parameter_list (type_parameter_declaration
    name: (identifier) @type-param.name
    type: (type_constraint . [(type_identifier) (qualified_type) (generic_type)] @type-param.bound .)))) @type-param.range
  (#not-any-of? @type-param.bound "any" "comparable"))
((method_declaration receiver: (parameter_list (parameter_declaration type: [
    (generic_type type_arguments: (type_arguments (type_elem (type_identifier) @name @definition.type_parameter)))
    (pointer_type (generic_type type_arguments: (type_arguments (type_elem (type_identifier) @name @definition.type_parameter))))
  ])))
  (#set! definition.namespace "any")
  (#not-eq? @name "_"))

; Labels have names of their own. `break`, `continue` and `goto` name one.
((labeled_statement label: (label_name) @name @definition.variable)
  (#set! definition.namespace "label"))
(break_statement (label_name) @reference.label)
(continue_statement (label_name) @reference.label)
(goto_statement (label_name) @reference.label)

; References.
(identifier) @reference
(type_identifier) @reference.type
((identifier) @ignore (#eq? @ignore "_"))
((type_identifier) @ignore (#eq? @ignore "_"))
(import_spec name: (package_identifier) @ignore)

; The grammar reads `fs[i](x)`, a call of an element of a list of functions, as a conversion
; to a generic type, and `f[A, B]`, a function with its type arguments, as a generic type. A name
; in these places can be a value or a type.
(type_conversion_expression type: (generic_type type: (type_identifier) @reference.any))
(argument_list (generic_type type: (type_identifier) @reference.any))
(type_instantiation_expression type: (type_identifier) @reference.any)
(type_conversion_expression type: (generic_type
  type_arguments: (type_arguments (type_elem (type_identifier) @reference.any))))

; The grammar reads each argument of `new` and `make` that is a lone name as a type. A function
; of the project can have such a name, and then its arguments are values.
((call_expression function: (identifier) @_function
  arguments: (argument_list (type_identifier) @reference.any))
  (#any-of? @_function "new" "make"))

; a.b and pkg.T
(selector_expression
  operand: (_) @reference.object
  field: (field_identifier) @reference.member) @reference.qualified
(qualified_type
  package: (package_identifier) @reference.object
  name: (type_identifier) @reference.member) @reference.qualified
(qualified_type package: (package_identifier) @reference)

; The key of a composite literal of a struct is a field of its type. A key of another type,
; such as a map, is a plain name.
(composite_literal type: (_) @reference.of
  body: (literal_value (keyed_element . (literal_element (identifier) @reference.field))))
; An element can elide its type: the element of the literal around it is then the type of its
; keys (`types.scm`).
(literal_value [
  (literal_element (literal_value (keyed_element . (literal_element (identifier) @reference.field))) @reference.of)
  (keyed_element (literal_element) . (literal_element (literal_value
    (keyed_element . (literal_element (identifier) @reference.field))) @reference.of))
  (keyed_element . (literal_element (literal_value
    (keyed_element . (literal_element (identifier) @reference.field))) @reference.of))
])

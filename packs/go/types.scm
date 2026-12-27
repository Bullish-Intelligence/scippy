; Written types and values.
((parameter_declaration name: (identifier) @name @definition.parameter type: (_) @type)
  (#not-eq? @name "_"))
((variadic_parameter_declaration name: (identifier) @name @definition.parameter) @type
  (#not-eq? @name "_"))
((var_spec name: (identifier) @name @definition.variable type: (_) @type)
  (#not-eq? @name "_"))
((const_spec (identifier) @name @definition.variable type: (_) @type)
  (#not-eq? @name "_"))

; One name takes the whole value.
((var_spec . name: (identifier) @name @definition.variable !type
  value: (expression_list . (_) @value .))
  (#not-eq? @name "_"))
((short_var_declaration left: (expression_list . (identifier) @name @definition.variable .)
  right: (expression_list . (_) @value .))
  (#not-eq? @name "_"))
((const_spec . (identifier) @name @definition.variable . value: (expression_list . (_) @value .))
  (#not-eq? @name "_"))
; Several names of one call take its results in order.
((short_var_declaration
  left: (expression_list . (identifier) @name @definition.variable . (identifier))
  right: (expression_list . (call_expression) @value .))
  (#set! definition.element "by-position")
  (#not-eq? @name "_"))
((short_var_declaration
  left: (expression_list (identifier) . (identifier) @name @definition.variable)
  right: (expression_list . (call_expression) @value .))
  (#set! definition.element "by-position")
  (#not-eq? @name "_"))
((var_spec name: (identifier) . name: (identifier) @name @definition.variable !type
  value: (expression_list . (call_expression) @value .))
  (#set! definition.element "by-position")
  (#not-eq? @name "_"))
((var_spec . name: (identifier) @name @definition.variable . name: (identifier) !type
  value: (expression_list . (call_expression) @value .))
  (#set! definition.element "by-position")
  (#not-eq? @name "_"))
; `v, ok := m[k]`, `x.(T)` and `<-c`: the first name has the value.
((short_var_declaration
  left: (expression_list . (identifier) @name @definition.variable . (identifier) .)
  right: (expression_list . [(index_expression) (type_assertion_expression) (unary_expression)] @value .))
  (#not-eq? @name "_"))
; `a, b := x, y`
((short_var_declaration
  left: (expression_list . (identifier) @name @definition.variable . (identifier) .)
  right: (expression_list . (_) @value . (_) .))
  (#not-eq? @name "_"))
((short_var_declaration
  left: (expression_list . (identifier) . (identifier) @name @definition.variable .)
  right: (expression_list . (_) . (_) @value .))
  (#not-eq? @name "_"))

; A loop. The first variable is an index, except of a map or a channel; the second one is an
; element.
((range_clause left: (expression_list . (identifier) @name @definition.variable) ":="
  right: (_) @iter)
  (#not-eq? @name "_"))
((range_clause left: (expression_list . (identifier) . (identifier) @name @definition.variable) ":=")
  @value
  (#not-eq? @name "_"))
(range_clause right: (_) @expr.head) @expr.index

; `case v := <-c:`
((receive_statement left: (expression_list . (identifier) @name @definition.variable) ":="
  right: (_) @value)
  (#not-eq? @name "_"))

; The switched name has the type of its value, and in `case T:` the type T.
((type_switch_statement alias: (expression_list (identifier) @name @definition.variable)
  value: (_) @value)
  (#not-eq? @name "_"))
(type_switch_statement alias: (expression_list (identifier) @narrow.name)
  (type_case . (_) @narrow.type . (comment)* . (statement_list) @narrow.range))
; A comment can stand before the type. A quantified `(comment)*` would let the first anchor slip
; past a type, so this is a pattern of its own.
(type_switch_statement alias: (expression_list (identifier) @narrow.name)
  (type_case . (comment)+ . (_) @narrow.type . (comment)* . (statement_list) @narrow.range))

((function_declaration name: (identifier) @name result: (_) @returns) @definition.function
  (#not-eq? @name "_"))
((method_declaration name: (field_identifier) @name result: (_) @returns) @definition.function
  (#set! definition.namespace "field")
  (#not-eq? @name "_"))
((method_elem name: (field_identifier) @name result: (_) @returns) @definition.function
  (#set! definition.namespace "field")
  (#not-eq? @name "_"))

; Expressions.
(selector_expression operand: (_) @expr.head field: (field_identifier) @expr.member) @expr.attr
(qualified_type package: (package_identifier) @expr.head name: (type_identifier) @expr.member) @expr.attr
(call_expression function: (_) @expr.head) @expr.call
; `append(s, x)` is a value of the type of `s`, and `new(T)` and `make(T, n)` give a value of
; the written type, unless the code declares the name itself (`@expr.builtin`).
((call_expression function: (identifier) @expr.builtin
  arguments: (argument_list . (_) @expr.head)) @expr.wrap
  (#eq? @expr.builtin "append"))
((call_expression function: (identifier) @expr.builtin
  arguments: (argument_list . (_) @expr.head)) @expr.cast
  (#any-of? @expr.builtin "new" "make"))
; `T{...}` is a value of the written type T, also when T is written where it stands.
(composite_literal type: (_) @expr.head) @expr.cast
; A value in a literal can elide its type: it is an element of the literal around it. A key of a
; map can too, and it is a key of that literal.
(composite_literal type: (_) @expr.head body: (literal_value) @expr.wrap)
(literal_value [
  (literal_element (literal_value) @expr.element)
  (keyed_element (literal_element) . (literal_element (literal_value) @expr.element))
]) @expr.head
(literal_value (keyed_element . (literal_element (literal_value) @expr.key))) @expr.head
(pointer_type (_) @expr.head) @expr.wrap
(parenthesized_type (_) @expr.head) @expr.wrap
(unary_expression operator: "&" operand: (_) @expr.head) @expr.wrap
(unary_expression operator: "*" operand: (_) @expr.head) @expr.wrap
(unary_expression operator: "<-" operand: (_) @expr.head) @expr.index
(parenthesized_expression (_) @expr.head) @expr.wrap
(slice_expression operand: (_) @expr.head) @expr.wrap
(generic_type type: (_) @expr.head) @expr.wrap
(type_instantiation_expression type: (_) @expr.head) @expr.wrap
(index_expression operand: (_) @expr.head) @expr.index
(type_assertion_expression type: (_) @expr.head) @expr.cast
(type_conversion_expression type: (_) @expr.head) @expr.cast

; Written containers have no name of their own.
((slice_type element: (_) @expr.arg) @expr.index (#set! expr.class "slice"))
((array_type element: (_) @expr.arg) @expr.index (#set! expr.class "slice"))
((implicit_length_array_type element: (_) @expr.arg) @expr.index (#set! expr.class "slice"))
((variadic_parameter_declaration type: (_) @expr.arg) @expr.index (#set! expr.class "slice"))
((map_type key: (_) @expr.arg value: (_) @expr.arg) @expr.index (#set! expr.class "map"))
((channel_type value: (_) @expr.arg) @expr.index (#set! expr.class "chan"))
((function_type result: (_) @expr.arg) @expr.index (#set! expr.class "func"))
((func_literal result: (_) @expr.arg) @expr.index (#set! expr.class "func"))

; A result list gives one value for each name, or for each type that has no name. One result is
; its type, and more are a tuple.
((_ result: (parameter_list (parameter_declaration !name type: (_) @expr.arg)) @expr.index)
  (#set! expr.class "tuple"))
((_ result: (parameter_list (parameter_declaration name: (identifier) @expr.arg)) @expr.index)
  (#set! expr.class "tuple"))
; A name of a list, `a, b T`, has the type that follows the names.
(parameter_declaration name: (identifier) @expr.cast type: (_) @expr.head)

; The source file is the root scope, and the files of a package share it (`[unit]`).
; A function body has no scope of its own: its parameters and its top-level names are in one
; block, so `a, err := f()` sees a parameter `a`.
((function_declaration) @scope
  (#set! scope.in-order "true") (#set! scope.hides-locals "true"))
((method_declaration) @scope
  (#set! scope.in-order "true") (#set! scope.hides-locals "true"))
((func_literal) @scope
  (#set! scope.in-order "true") (#set! scope.hides-locals "true"))

; The implicit and explicit blocks inside a body. A name is bound from its declaration on.
((statement_list (block) @scope) (#set! scope.in-order "true"))
((labeled_statement (block) @scope) (#set! scope.in-order "true"))
((if_statement (block) @scope) (#set! scope.in-order "true"))
((for_statement body: (block) @scope) (#set! scope.in-order "true"))
((if_statement) @scope (#set! scope.in-order "true"))
((for_statement) @scope (#set! scope.in-order "true"))
((expression_switch_statement) @scope (#set! scope.in-order "true"))
((type_switch_statement) @scope (#set! scope.in-order "true"))
((select_statement) @scope (#set! scope.in-order "true"))
((expression_case) @scope (#set! scope.in-order "true"))
((type_case) @scope (#set! scope.in-order "true"))
((default_case) @scope (#set! scope.in-order "true"))
((communication_case) @scope (#set! scope.in-order "true"))

; A type holds its type parameters and its fields or methods. A function type and an interface
; method hold the names of their parameters.
(type_spec) @scope
(function_type) @scope
(method_elem) @scope

; A type without a name holds its members. A named one does so through its `type_spec`.
[
  (composite_literal type: [(struct_type) (interface_type)] @scope)
  (type_case [(struct_type) (interface_type)] @scope)
  (type_elem [(struct_type) (interface_type)] @scope)
  (function_declaration result: [(struct_type) (interface_type)] @scope)
  (method_declaration result: [(struct_type) (interface_type)] @scope)
  (func_literal result: [(struct_type) (interface_type)] @scope)
  (slice_type element: [(struct_type) (interface_type)] @scope)
  (array_type element: [(struct_type) (interface_type)] @scope)
  (implicit_length_array_type element: [(struct_type) (interface_type)] @scope)
  (map_type key: [(struct_type) (interface_type)] @scope)
  (map_type value: [(struct_type) (interface_type)] @scope)
  (channel_type value: [(struct_type) (interface_type)] @scope)
  (pointer_type [(struct_type) (interface_type)] @scope)
  (var_spec type: [(struct_type) (interface_type)] @scope)
  (parameter_declaration type: [(struct_type) (interface_type)] @scope)
  (field_declaration type: [(struct_type) (interface_type)] @scope)
  (type_assertion_expression type: [(struct_type) (interface_type)] @scope)
  (variadic_parameter_declaration type: [(struct_type) (interface_type)] @scope)
]

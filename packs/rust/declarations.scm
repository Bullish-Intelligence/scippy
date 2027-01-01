; Declarations.
; `@definition.<kind>` marks the whole declaration, and `@name` marks its identifier.

; Functions. A trait and an `extern` block declare functions with no body.
((function_item name: (identifier) @name body: (_) @body) @definition.function)
(function_signature_item name: (identifier) @name) @definition.function

; Types. A tuple struct and a unit struct are also a value: the constructor.
((struct_item name: (type_identifier) @name body: (field_declaration_list) @body) @definition.class)
((struct_item name: (type_identifier) @name body: (ordered_field_declaration_list) @body) @definition.class
  (#set! definition.namespace "any"))
((struct_item name: (type_identifier) @name !body) @definition.class
  (#set! definition.namespace "any"))
((union_item name: (type_identifier) @name body: (_) @body) @definition.class)
((enum_item name: (type_identifier) @name body: (_) @body) @definition.enum)
((trait_item name: (type_identifier) @name body: (_) @body) @definition.interface)
(trait_item name: (type_identifier) @name
  bounds: (trait_bounds [(type_identifier) (scoped_type_identifier) (generic_type)] @bound)) @definition.interface
(trait_item name: (type_identifier) @name
  (where_clause (where_predicate left: (type_identifier) @_own
    bounds: (trait_bounds [(type_identifier) (scoped_type_identifier) (generic_type)] @bound)))
  (#eq? @_own "Self")) @definition.interface
(type_item name: (type_identifier) @name type: (_) @type) @definition.type_alias
(associated_type name: (type_identifier) @name) @definition.type_alias

; Parts of a type.
((enum_variant name: (identifier) @name) @definition.field
  (#set! definition.namespace "any"))
((enum_variant name: (identifier) @name body: (field_declaration_list) @body) @definition.field
  (#set! definition.namespace "any"))
(field_declaration name: (field_identifier) @name type: (_) @type) @definition.field

(const_item name: (identifier) @name type: (_) @type) @definition.variable
(static_item name: (identifier) @name type: (_) @type) @definition.variable

; Modules. `mod x;` names a module with its own file.
((mod_item name: (identifier) @name body: (_) @body) @definition.namespace)
(mod_item name: (identifier) @module-file !body)
((attribute_item (attribute (identifier) @_path value: (string_literal (string_content) @module-file.path)))
  . (mod_item name: (identifier) @module-file !body)
  (#eq? @_path "path"))

; A generic parameter is visible in the whole item, also in its head.
(_ type_parameters: (type_parameters
  (type_parameter name: (type_identifier) @name) @definition.type_parameter)) @visible
(_ type_parameters: (type_parameters
  (type_parameter name: (type_identifier) @name
    bounds: (trait_bounds [(type_identifier) (scoped_type_identifier) (generic_type)] @bound))
  @definition.type_parameter)) @visible
((_ type_parameters: (type_parameters
    (type_parameter name: (type_identifier) @name) @definition.type_parameter)
  (where_clause (where_predicate left: (type_identifier) @_left
    bounds: (trait_bounds [(type_identifier) (scoped_type_identifier) (generic_type)] @bound)))) @visible
  (#eq? @name @_left))
((_ type_parameters: (type_parameters
  (const_parameter name: (identifier) @name) @definition.type_parameter)) @visible
  (#set! definition.namespace "any"))

; Parameters of functions and of closures.
(parameter pattern: (identifier) @name @definition.parameter)
(closure_parameters (identifier) @name @definition.parameter)
((self_parameter (self) @name @definition.parameter)
  (#set! definition.receiver "instance"))
(function_item
  parameters: (parameters (parameter pattern: [
    (tuple_pattern) (tuple_struct_pattern) (struct_pattern) (slice_pattern) (ref_pattern)
    (reference_pattern) (mut_pattern) (captured_pattern) (or_pattern)
  ] @binds type: (_) @type))
  body: (_) @visible.until)
(closure_expression parameters: (closure_parameters [
    (tuple_pattern) (tuple_struct_pattern) (struct_pattern) (slice_pattern) (ref_pattern)
    (reference_pattern) (mut_pattern) (captured_pattern) (or_pattern)
  ] @binds)) @visible.until
(closure_expression parameters: (closure_parameters (parameter pattern: [
    (tuple_pattern) (tuple_struct_pattern) (struct_pattern) (slice_pattern) (ref_pattern)
    (reference_pattern) (mut_pattern) (captured_pattern) (or_pattern)
  ] @binds))) @visible.until

; Patterns. A name is visible after the statement or the condition that binds it, so
; `let x = f(x)` reads the earlier `x`.
; `@value` or `@type` is what the pattern takes apart.
(let_declaration pattern: (_) @binds type: (_)? @type value: (_)? @value) @visible.after
((for_expression pattern: (_) @binds value: (_) @value @visible.after) @visible.until
  (#set! binds.step "element"))
(match_arm pattern: (match_pattern . (_) @binds)) @visible.until
(match_expression value: (_) @value
  body: (match_block (match_arm pattern: (match_pattern . (_) @binds)) @visible.until))
(match_arm pattern: (match_pattern
  condition: (let_condition pattern: (_) @binds value: (_) @value) @visible.after)) @visible.until
(match_arm pattern: (match_pattern
  condition: (let_chain (let_condition pattern: (_) @binds value: (_) @value) @visible.after))) @visible.until
(if_expression
  condition: (let_condition pattern: (_) @binds value: (_) @value) @visible.after
  consequence: (_) @visible.until)
(if_expression
  condition: (let_chain (let_condition pattern: (_) @binds value: (_) @value) @visible.after)
  consequence: (_) @visible.until)
(while_expression
  condition: (let_condition pattern: (_) @binds value: (_) @value) @visible.after
  body: (_) @visible.until)
(while_expression
  condition: (let_chain (let_condition pattern: (_) @binds value: (_) @value) @visible.after)
  body: (_) @visible.until)

; The parameters of a closure that a method of a value takes. The method says what they are.
(call_expression
  function: [
    (field_expression value: (_) @value field: (field_identifier) @binds.method)
    (generic_function function: (field_expression value: (_) @value field: (field_identifier) @binds.method))
  ]
  arguments: (arguments (closure_expression parameters: (closure_parameters) @binds)))

; Names that the text of a macro call binds: closures, `let`, and `for`. The text is a list of
; tokens. A `|` after an opening bracket or a comma opens the parameters of a closure.
((token_tree
    "|" @_open .
    (identifier) @name @definition.parameter @visible.after . ["|" "," ":"] @_after) @visible.until
  (#match? @name "^[a-z_]")
  (#follows-adjacent? @_open "(" "[" "{" "," "=" "=>" "move") (#adjacent? @_open @name) (#adjacent? @name @_after))
((token_tree
    "|" @_open . ["&" (mutable_specifier)] @_mark .
    (identifier) @name @definition.parameter @visible.after . ["|" "," ":"] @_after) @visible.until
  (#match? @name "^[a-z_]")
  (#follows-adjacent? @_open "(" "[" "{" "," "=" "=>" "move") (#adjacent? @_open @_mark)
  (#adjacent? @_mark @name) (#adjacent? @name @_after))
((token_tree
    "|" @_open . (identifier) @_first . "," @_comma .
    (identifier) @name @definition.parameter @visible.after . ["|" ":"] @_after) @visible.until
  (#match? @name "^[a-z_]")
  (#follows-adjacent? @_open "(" "[" "{" "," "=" "=>" "move") (#adjacent? @_open @_first) (#adjacent? @_first @_comma)
  (#adjacent? @_comma @name) (#adjacent? @name @_after))
((token_tree
    "|" @_open .
    (token_tree (identifier) @name @definition.parameter) @visible.after . ["|" "," ":"] @_after) @visible.until
  (#match? @name "^[a-z_]")
  (#follows-adjacent? @_open "(" "[" "{" "," "=" "=>" "move") (#adjacent? @_open @visible.after) (#adjacent? @visible.after @_after))
(token_tree "let" . (mutable_specifier)? . (identifier) @name @definition.variable
  ";" @visible.after) @visible.until
(token_tree "for" . (identifier) @name @definition.variable . "in" @visible.after) @visible.until

; A pattern of `matches!` binds its names for the guard. The pattern starts after the first comma.
((macro_invocation macro: (_) @_macro
    (token_tree "," (identifier) @name @definition.variable . "if" @visible.after) @visible.until)
  (#eq? @_macro "matches") (#match? @name "^[a-z_]"))
((macro_invocation macro: (_) @_macro
    (token_tree ","
      [(token_tree (identifier) @name @definition.variable . [")" "]" "}" "," "|" "@"])
       (token_tree (token_tree (identifier) @name @definition.variable . [")" "]" "}" "," "|" "@"]))]
      "if" @visible.after) @visible.until)
  (#eq? @_macro "matches") (#match? @name "^[a-z_]"))

; The items that code outside their module can use.
(_ (visibility_modifier)) @public
(mod_item (visibility_modifier) name: (identifier) @public !body)
(use_declaration (visibility_modifier) argument: (_) @public)

; References: every identifier and type name, unless a more specific pattern says otherwise.
(identifier) @reference
(type_identifier) @reference.type
(self) @reference
; A field or a method of a value. The type of the value decides. A call names a method.
((field_expression value: (_) @reference.object field: (field_identifier) @reference.member) @reference.qualified
  (#set! reference.namespace "field"))
((call_expression function: (field_expression value: (_) @reference.object field: (field_identifier) @reference.member) @reference.qualified))
((generic_function function: (field_expression value: (_) @reference.object field: (field_identifier) @reference.member) @reference.qualified))

; `create_exception!(module, Name, Base)` of PyO3 declares the public struct `Name`.
((macro_invocation macro: (_) @_macro
  (token_tree . (identifier) . (identifier) @name)) @definition.class
  (#match? @_macro "(^|::)create_exception$"))
((macro_invocation macro: (_) @_macro) @public
  (#match? @_macro "(^|::)create_exception$"))

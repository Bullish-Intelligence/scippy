; Paths: each name is looked up in what the name before it stands for.

; a::b in an expression names a value. A path before `::` names a module or a type.
((scoped_identifier path: (_) @path.scope name: (identifier) @path.name) @path
  (#set! path.namespace "value"))
((scoped_identifier !path name: (identifier) @path.name) @path
  (#set! path.namespace "value"))
((scoped_type_identifier path: (_) @path.scope name: (type_identifier) @path.name) @path
  (#set! path.namespace "type"))
((scoped_type_identifier !path name: (type_identifier) @path.name) @path
  (#set! path.namespace "type"))
((_ path: (scoped_identifier path: (_) @path.scope name: (identifier) @path.name) @path)
  (#set! path.namespace "type"))
((_ path: (scoped_identifier !path name: (identifier) @path.name) @path)
  (#set! path.namespace "type"))
((generic_type type: (scoped_identifier path: (_) @path.scope name: (identifier) @path.name) @path)
  (#set! path.namespace "type"))
(scoped_identifier path: (identifier) @reference.type)
(scoped_type_identifier path: (identifier) @reference.type)
(generic_type type: (identifier) @reference.type)
; An argument between `<` and `>` can be a constant: `chunks::<SIZE>()`.
(type_arguments (type_identifier) @reference.any)
; super::super::a
(scoped_identifier path: (_) @expr.head name: (super) @expr.member) @expr.attr

(generic_type type: (_) @expr.head
  type_arguments: (type_arguments
    [(type_identifier) (primitive_type) (scoped_type_identifier) (generic_type) (reference_type)
     (tuple_type) (array_type) (unit_type) (dynamic_type) (abstract_type) (function_type)
     (pointer_type) (never_type) (bounded_type) (macro_invocation) (metavariable)
     (removed_trait_bound) (block) (negative_literal) (integer_literal) (boolean_literal)
     (char_literal) (string_literal) (raw_string_literal) (float_literal)]? @expr.arg)) @expr.index
; Vec::<T>::new, <T>::new, and <T as Trait>::new, which names the part of the trait.
(bracketed_type (qualified_type alias: (_) @expr.head)) @expr.wrap
(bracketed_type [(type_identifier) (scoped_type_identifier) (generic_type)] @expr.head) @expr.wrap

; The fields of a literal and of a pattern.
((struct_expression
    name: (_) @path.scope
    body: (field_initializer_list (field_initializer field: (field_identifier) @path.name)))
  (#set! path.namespace "field"))
((struct_pattern
    type: (_) @path.scope
    (field_pattern name: (field_identifier) @path.name))
  (#set! path.namespace "field"))

; The text of a macro call is a list of tokens. A name with an uppercase letter can be a type or a
; value. A name after a dot is a part of a value.
((token_tree (identifier) @reference.any)
  (#match? @reference.any "^[A-Z]"))
((token_tree (identifier) @reference.type . "::" @_dots)
  (#adjacent? @reference.type @_dots))
((token_tree "::" @_dots . (identifier) @reference.member)
  (#adjacent? @_dots @reference.member))
((token_tree "." @_dot . (identifier) @reference.member)
  (#adjacent? @_dot @reference.member))
((token_tree [(identifier) (self) (super) (crate)] @path.scope . "::" @_dots . (identifier) @path.name)
  (#adjacent? @path.scope @_dots)
  (#adjacent? @_dots @path.name)
  (#set! path.namespace "any"))
; A part of a value in a macro: `self.name` and `x.name`, at the start of an argument.
((token_tree
    [(identifier) (self)] @reference.object . "." @_dot .
    (identifier) @reference.member @reference.qualified . (token_tree "(") @_call)
  (#adjacent? @reference.object @_dot)
  (#adjacent? @_dot @reference.member)
  (#adjacent? @reference.member @_call)
  (#follows? @reference.object
    "(" "[" "{" "," "&" "!" "==" "!=" "=" "&&" "||" ":" "=>"))
((token_tree
    [(identifier) (self)] @reference.object . "." @_dot .
    (identifier) @reference.member @reference.qualified . [")" "]" "}" "," ";" "." "?" "==" "!=" "&&" "||" "=>"] @_after)
  (#adjacent? @reference.object @_dot)
  (#adjacent? @_dot @reference.member)
  (#adjacent? @reference.member @_after)
  (#follows? @reference.object
    "(" "[" "{" "," "&" "!" "==" "!=" "=" "&&" "||" ":" "=>")
  (#set! reference.namespace "field"))
; `name: value` names a field of a literal, and `name = value` a setting of the macro.
((token_tree (identifier) @path.scope . (token_tree . "{" (identifier) @path.name . ":" @_colon) @_body)
  (#adjacent? @path.scope @_body)
  (#adjacent? @path.name @_colon)
  (#set! path.namespace "field"))
((token_tree (identifier) @reference.member . ":" @_colon)
  (#adjacent? @reference.member @_colon))
((token_tree (identifier) @ignore . "=" @_equals)
  (#adjacent? @ignore @_equals))

; Imports.
(use_declaration argument: (_) @import.tree)

; Not read: the names of macros, the code of macros, attributes, lifetimes, and labels.
(use_declaration argument: (_) @ignore)
(extern_crate_declaration) @ignore
(macro_invocation macro: (_) @ignore)
(macro_definition) @ignore
(attribute_item) @ignore
(inner_attribute_item) @ignore
(visibility_modifier) @ignore
(lifetime) @ignore
(label) @ignore
(type_binding name: (type_identifier) @ignore)
; `self` before `::` is the module.
(scoped_identifier path: (self) @ignore)
((token_tree (self) @ignore . "::" @_dots)
  (#adjacent? @ignore @_dots))

; The text of `stringify!` is no code.
((macro_invocation macro: (_) @_macro (token_tree) @ignore)
  (#eq? @_macro "stringify"))
((token_tree (identifier) @_macro . "!" . (token_tree) @ignore)
  (#eq? @_macro "stringify"))

; A macro can bind or declare a name that it takes as a whole argument. Those of the standard library that
; are used with a value do not, and nor do those of a log.
((macro_invocation macro: (_) @_macro
    (token_tree ["(" "[" "{" "," ";" (mutable_specifier)] . (identifier) @macro.reach
      . [")" "]" "}" "," ";" ":" "=" "=>"]))
  (#not-match? @_macro
    "(^|::)((debug_)?assert(_eq|_ne)?|dbg|e?print(ln)?|format(_args)?|matches|panic|todo|unimplemented|unreachable|vec|write(ln)?|trace|debug|info|warn|error)$"))

; A macro can add items to a type that its code or its arguments name.
(macro_definition) @macro.reach
([(source_file (macro_invocation) @macro.reach)
  (source_file (expression_statement (macro_invocation) @macro.reach))
  (mod_item body: (declaration_list (macro_invocation) @macro.reach))])
((impl_item body: (declaration_list (macro_invocation))) @macro.reach)

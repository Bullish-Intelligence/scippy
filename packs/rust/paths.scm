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

; Vec::<T>::new, <T>::new, and <T as Trait>::new, which names the part of the trait.
(generic_type type: (_) @expr.head) @expr.wrap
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

; self.field and self.method(): the type is the one that holds the code.
((field_expression value: (self) @path.scope field: (field_identifier) @path.name)
  (#set! path.namespace "field")
  (#set! path.own "true"))
((call_expression function: (field_expression value: (self) @path.scope field: (field_identifier) @path.name))
  (#set! path.namespace "value")
  (#set! path.own "true"))
((generic_function function: (field_expression value: (self) @path.scope field: (field_identifier) @path.name))
  (#set! path.namespace "value")
  (#set! path.own "true"))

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
((token_tree (self) . "." @_dot . (identifier) @path.name . (token_tree "(") @_call)
  (#adjacent? @_dot @path.name)
  (#adjacent? @path.name @_call)
  (#set! path.namespace "value")
  (#set! path.own "true"))
((token_tree (self) . "." @_dot . (identifier) @path.name . [")" "]" "}" "," ";" "." "?" "==" "!=" "&&" "||" "=>"] @_after)
  (#adjacent? @_dot @path.name)
  (#adjacent? @path.name @_after)
  (#set! path.namespace "field")
  (#set! path.own "true"))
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

; Scopes and imports.

; Items of a file see each other in any order.
(source_file) @scope
; Parameters belong to the function; the body reads them.
((function_item body: (_) @scope.inner) @scope)
; `let` binds from its place on.
((block) @scope
  (#set! scope.in-order "true"))

; use util::helper;
(use_declaration
  argument: (scoped_identifier
    path: (identifier) @import.module
    name: (identifier) @import.name @import.item)) @import
; use crate::util::helper;
(use_declaration
  argument: (scoped_identifier
    path: (scoped_identifier path: (crate) name: (identifier) @import.module)
    name: (identifier) @import.name @import.item)) @import

; The segments of a module path, and `mod x;`, are not lexical references.
(use_declaration argument: (scoped_identifier path: (_) @ignore))
(mod_item name: (identifier) @ignore)

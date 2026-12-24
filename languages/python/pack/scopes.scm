; Scopes, imports, and qualified names.

(module) @scope
; The default values and the annotations of a function read the scope around it. Its body reads it.
(function_definition body: (_) @scope.inner) @scope
(lambda body: (_) @scope.inner) @scope
(list_comprehension) @scope
(set_comprehension) @scope
(dictionary_comprehension) @scope
(generator_expression) @scope

; A class body binds names for its own code. Its methods do not see them.
((class_definition) @scope
  (#set! scope.hide-from-children "true")
  (#set! scope.members "true"))

; import a.b      -> binds a
; import a.b as c -> binds c to a.b
; from m import x [as y]; from . import x
(import_statement name: (dotted_name . (identifier) @import.name @import.module)) @import
(import_statement
  name: (aliased_import name: (dotted_name) @import.module alias: (identifier) @import.name)) @import
(import_from_statement
  module_name: (_) @import.module
  name: (dotted_name . (identifier) @import.name @import.item .)) @import
(import_from_statement
  module_name: (_) @import.module
  name: (aliased_import name: (dotted_name) @import.item alias: (identifier) @import.name)) @import
(import_from_statement module_name: (_) @import.module (wildcard_import) @import.glob) @import

; The names in a module path are not lexical references.
(import_from_statement module_name: (_) @ignore)
(import_statement name: (dotted_name (identifier) @ignore))
(import_statement name: (aliased_import name: (dotted_name) @ignore))

; nonlocal x and global x: an assignment to x in this scope binds no new name.
(nonlocal_statement (identifier) @unbind)
(global_statement (identifier) @unbind)

; Qualified names: a.b, a.b.c. A member of `self` is a member of the class.
(attribute
  object: (_) @reference.object
  attribute: (identifier) @reference.member) @reference.qualified
((attribute
  object: (identifier) @reference.object
  attribute: (identifier) @reference.member) @reference.qualified
  (#eq? @reference.object "self")
  (#set! reference.own "true"))

; Keyword arguments: f(name=value).
(call function: (_) @reference.callee
  arguments: (argument_list (keyword_argument name: (identifier) @reference.named)))

; Module paths: each segment of a dotted path names the module up to that segment.
(import_statement name: (dotted_name (identifier) @path.segment) @path.module)
(import_statement name: (aliased_import name: (dotted_name (identifier) @path.segment) @path.module))
(import_from_statement module_name: (dotted_name (identifier) @path.segment) @path.module)
(import_from_statement module_name: (relative_import (import_prefix) @path.dots (dotted_name (identifier) @path.segment) @path.module))

; An augmented assignment to a member reads and writes a member that a declaration elsewhere
; binds. It declares no field.
(augmented_assignment left: (attribute attribute: (identifier) @no-definition))

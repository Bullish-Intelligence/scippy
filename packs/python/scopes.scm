; Scopes, imports, and qualified names.

; The code of a module and of a class body runs in the order of the text. The body of a function
; and of a lambda runs later.
((module) @scope
  (#set! scope.in-order "true"))
; The default values and the annotations of a function read the scope around it. Its body reads it.
((function_definition body: (_) @scope.inner) @scope
  (#set! scope.deferred "true"))
((lambda body: (_) @scope.inner) @scope
  (#set! scope.deferred "true"))
; A comprehension is a loop inside an expression. `:=` in it binds in the function or the module
; around it.
([(list_comprehension) (set_comprehension) (dictionary_comprehension) (generator_expression)] @scope
  (#set! scope.expression "true"))
[(list_comprehension) (set_comprehension) (dictionary_comprehension) (generator_expression)] @loop

; A class body binds names for its own code. Its methods do not see them. The bases and the
; keywords of the class read the scope around it.
((class_definition body: (_) @scope.inner) @scope
  (#set! scope.hide-from-children "true")
  (#set! scope.members "true")
  (#set! scope.in-order "true"))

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

; An `if` runs one of its blocks, and an `else` runs when no other one does.
(if_statement consequence: (block) @choice.branch) @choice
(if_statement alternative: (elif_clause consequence: (block) @choice.branch)) @choice
(if_statement alternative: (else_clause body: (block) @choice.default)) @choice

; A class statement always binds its name. A class before it with the same name is gone. For a
; function this is not worth a rule: two functions of one name in one block have one symbol.
(class_definition) @rebinds

; Code that can bind nothing: code that the program can skip, and a bare annotation. A span here
; is never the whole of a block that is a branch above, so take the part of an expression that can
; be skipped, not the expression.
(block) @maybe
(for_statement left: (_) @maybe)
(except_clause) @maybe
(case_clause) @maybe
(boolean_operator right: (_) @maybe)
(conditional_expression . (_) @maybe)
(conditional_expression (_) @maybe .)
(list_comprehension body: (_) @maybe)
(set_comprehension body: (_) @maybe)
(dictionary_comprehension body: (_) @maybe)
(generator_expression body: (_) @maybe)
(for_in_clause) @maybe
(if_clause) @maybe
(assignment left: (_) @maybe !right)

; The names in a module path are not lexical references.
(import_from_statement module_name: (_) @ignore)
(import_statement name: (dotted_name (identifier) @ignore))
(import_statement name: (aliased_import name: (dotted_name) @ignore))

; nonlocal x and global x: an assignment to x in this scope binds no new name.
(nonlocal_statement (identifier) @unbind)
(global_statement (identifier) @unbind)

; Qualified names: a.b, a.b.c.
(attribute
  object: (_) @reference.object
  attribute: (identifier) @reference.member) @reference.qualified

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

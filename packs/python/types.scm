; The written types, the values, and the expressions that the type layer reads.

(parameter/typed_parameter . (identifier) @name @definition.parameter type: (type (_) @type))
(typed_default_parameter name: (identifier) @name @definition.parameter type: (type (_) @type))
(assignment left: (identifier) @name @definition.variable type: (type (_) @type))
(assignment left: (identifier) @name @definition.variable right: (_) @value)

; *args: T holds a tuple of T. **kwargs: T holds a mapping from text to T.
((parameter/typed_parameter (list_splat_pattern (identifier) @name @definition.parameter) type: (type (_) @type))
  (#set! definition.packing "positional"))
((parameter/typed_parameter (dictionary_splat_pattern (identifier) @name @definition.parameter) type: (type (_) @type))
  (#set! definition.packing "keyword"))

(for_statement left: (identifier) @name @definition.variable right: (_) @iter)
((for_statement left: (pattern_list . (identifier) @name @definition.variable) right: (_) @iter) (#set! definition.element "0"))
((for_statement left: (pattern_list . (_) . (identifier) @name @definition.variable) right: (_) @iter) (#set! definition.element "1"))
((for_statement left: (pattern_list . (_) . (_) . (identifier) @name @definition.variable) right: (_) @iter) (#set! definition.element "2"))
((assignment left: (pattern_list . (identifier) @name @definition.variable) right: (_) @value) (#set! definition.element "0"))
((assignment left: (pattern_list . (_) . (identifier) @name @definition.variable) right: (_) @value) (#set! definition.element "1"))
((assignment left: (pattern_list . (_) . (_) . (identifier) @name @definition.variable) right: (_) @value) (#set! definition.element "2"))
(for_in_clause left: (identifier) @name @definition.variable right: (_) @iter)
(with_item value: (as_pattern (_) @enter alias: (as_pattern_target (identifier) @name @definition.variable)))

; A type variable stands for its bound, or for one of its constraints. A name that no bound
; limits says nothing. The bound is a type, so it can be a quoted name that reads every binding.
((assignment left: (identifier) @name @definition.variable
    right: (call function: [(identifier) (attribute)] @_ctor
      arguments: (argument_list (keyword_argument name: (identifier) @_key value: (_) @bound))))
  (#match? @_ctor "(^|\\.)TypeVar$")
  (#eq? @_key "bound"))
((assignment left: (identifier) @name @definition.variable
    right: (call function: [(identifier) (attribute)] @_ctor
      arguments: (argument_list . (_) [(identifier) (attribute) (string) (subscript) (binary_operator)] @bound)))
  (#match? @_ctor "(^|\\.)TypeVar$"))

; A type parameter that the head of a function or of a class writes: inside the definition, the
; name stands for its bound or for its constraints.
(_ type_parameters: (type_parameter
    (type (constrained_type . (type (identifier) @type-param.name) . (type (_) @type-param.bound))))) @type-param.range

; Functions: the written return type, async, and properties.
(function_definition name: (identifier) @name return_type: (type (_) @returns)) @definition.function
((function_definition "async" name: (identifier) @name) @definition.function
  (#set! definition.async "true"))
((decorated_definition (decorator (identifier) @_decor) definition: (function_definition name: (identifier) @name) @definition.function)
  (#match? @_decor "^(property|cached_property)$")
  (#set! definition.property "true"))

; Classes: the declared bases.
(class_definition name: (identifier) @name
  superclasses: (argument_list [(identifier) (attribute) (subscript)] @base)) @definition.class

; A metaclass can build a constructor from the fields, as a decorator can.
((class_definition superclasses: (argument_list (keyword_argument name: (identifier) @_key))) @built
  (#eq? @_key "metaclass"))

; obj.x: T = v   and   obj.x = v, where obj is the receiver of a method.
(assignment left: (attribute object: (identifier) @owner attribute: (identifier) @name @definition.field) type: (type (_) @type))
(assignment left: (attribute object: (identifier) @owner attribute: (identifier) @name @definition.field) right: (_) @value)

; The first parameter of a method holds the instance, or the class for a classmethod. It can
; carry an annotation. A static method has no receiver.
((class_definition body: (block (function_definition parameters: (parameters . (identifier) @name @definition.parameter))))
  (#set! definition.receiver "instance"))
((class_definition body: (block (function_definition parameters: (parameters . (comment)+ . (identifier) @name @definition.parameter))))
  (#set! definition.receiver "instance"))
((class_definition body: (block (function_definition parameters: (parameters . (typed_parameter . (identifier) @name @definition.parameter)))))
  (#set! definition.receiver "instance"))
((class_definition body: (block (function_definition parameters: (parameters . (comment)+ . (typed_parameter . (identifier) @name @definition.parameter)))))
  (#set! definition.receiver "instance"))
((class_definition body: (block (decorated_definition (decorator (_) @_decor)
    definition: (function_definition parameters: (parameters . (identifier) @name @definition.parameter)))))
  (#not-match? @_decor "^(staticmethod|classmethod)$")
  (#set! definition.receiver "instance"))
((class_definition body: (block (decorated_definition (decorator (_) @_decor)
    definition: (function_definition parameters: (parameters . (comment)+ . (identifier) @name @definition.parameter)))))
  (#not-match? @_decor "^(staticmethod|classmethod)$")
  (#set! definition.receiver "instance"))
((class_definition body: (block (decorated_definition (decorator (_) @_decor)
    definition: (function_definition parameters: (parameters . (typed_parameter . (identifier) @name @definition.parameter))))))
  (#not-match? @_decor "^(staticmethod|classmethod)$")
  (#set! definition.receiver "instance"))
((class_definition body: (block (decorated_definition (decorator (_) @_decor)
    definition: (function_definition parameters: (parameters . (comment)+ . (typed_parameter . (identifier) @name @definition.parameter))))))
  (#not-match? @_decor "^(staticmethod|classmethod)$")
  (#set! definition.receiver "instance"))
((class_definition body: (block (decorated_definition (decorator (_) @_decor)
    definition: (function_definition parameters: (parameters . (identifier) @name @definition.parameter)))))
  (#eq? @_decor "classmethod")
  (#set! definition.receiver "class"))
((class_definition body: (block (decorated_definition (decorator (_) @_decor)
    definition: (function_definition parameters: (parameters . (comment)+ . (identifier) @name @definition.parameter)))))
  (#eq? @_decor "classmethod")
  (#set! definition.receiver "class"))
((class_definition body: (block (decorated_definition (decorator (_) @_decor)
    definition: (function_definition parameters: (parameters . (typed_parameter . (identifier) @name @definition.parameter))))))
  (#eq? @_decor "classmethod")
  (#set! definition.receiver "class"))
((class_definition body: (block (decorated_definition (decorator (_) @_decor)
    definition: (function_definition parameters: (parameters . (comment)+ . (typed_parameter . (identifier) @name @definition.parameter))))))
  (#eq? @_decor "classmethod")
  (#set! definition.receiver "class"))

; Loops: the code of a loop can run again.
(for_statement) @loop
(while_statement) @loop

; The list of names that a module exports. A star import brings the names of a list that is
; written out in full as a sequence of strings, also the private ones. The assignments with
; `=` and `+=` join.
((_ left: (identifier) @_name right: (_) @exports.source)
  (#eq? @_name "__all__"))
((_ left: (identifier) @_name right: [(list) (tuple)] @exports.source @exports.sequence)
  (#eq? @_name "__all__"))
((_ left: (identifier) @_name right: [(list (_) @exports.element) (tuple (_) @exports.element)] @exports.source)
  (#eq? @_name "__all__"))
((_ left: (identifier) @_name right: [(list (string (string_content) @exports.item) @exports.element) (tuple (string (string_content) @exports.item) @exports.element)] @exports.source)
  (#eq? @_name "__all__"))

; Expression nodes.
(attribute object: (_) @expr.head attribute: (identifier) @expr.member) @expr.attr
(call function: (_) @expr.head) @expr.call
(await (_) @expr.head) @expr.await
(subscript value: (_) @expr.head subscript: (_) @expr.arg) @expr.index
(subscript value: (_) @expr.head subscript: (slice)) @expr.slice
(generic_type (_) @expr.head (type_parameter (type (_) @expr.arg))) @expr.index
(parenthesized_expression (_) @expr.head) @expr.wrap
(binary_operator left: (_) @expr.arg operator: "|" right: (_) @expr.arg) @expr.union
(tuple (_) @expr.arg) @expr.tuple
(none) @expr.none
(string (string_content) @expr.text) @expr.str

; if isinstance(x, T): x has type T inside the block.
((if_statement condition: (call function: (identifier) @_fn
    arguments: (argument_list . (identifier) @narrow.name . (_) @narrow.type .))
  consequence: (_) @narrow.range)
  (#eq? @_fn "isinstance"))
((elif_clause condition: (call function: (identifier) @_fn
    arguments: (argument_list . (identifier) @narrow.name . (_) @narrow.type .))
  consequence: (_) @narrow.range)
  (#eq? @_fn "isinstance"))

; assert isinstance(x, T): x has type T in the rest of the block.
((_ (assert_statement (call function: (identifier) @_fn
    arguments: (argument_list . (identifier) @narrow.name . (_) @narrow.type .)) ) @narrow.after) @narrow.range
  (#eq? @_fn "isinstance"))

; type X = ...   (the alias is a name that holds a type)
(type_alias_statement . (type . (identifier) @name @definition.variable) . (type (_) @value))
(type_alias_statement . (type (generic_type . (identifier) @name @definition.variable)) . (type (_) @value))

; An annotation reads every binding of the module, as the type checkers read it.
(type) @deferred

; A quoted annotation holds code. The engine reads the code when the string is one piece. The
; strings of `Literal` and `Annotated` are values, not annotations.
(_
  [type: (type (string (string_content) @embedded))
   return_type: (type (string (string_content) @embedded))])
((generic_type (identifier) @_head (type_parameter (type (string (string_content) @embedded))))
  (#not-match? @_head "^(Literal|Annotated)$"))
((type (subscript value: (_) @_head subscript: (string (string_content) @embedded)))
  (#not-match? @_head "(^|\\.)(Literal|Annotated)$"))
(type (binary_operator [left: (string (string_content) @embedded) right: (string (string_content) @embedded)]))
(type (binary_operator left: (binary_operator [left: (string (string_content) @embedded) right: (string (string_content) @embedded)])))

; The bound of a type variable can be a quoted name. It reads every binding.
((assignment right: (call function: [(identifier) (attribute)] @_ctor
    arguments: (argument_list (keyword_argument name: (identifier) @_key value: (_) @deferred))))
  (#match? @_ctor "(^|\\.)TypeVar$")
  (#eq? @_key "bound"))
((assignment right: (call function: [(identifier) (attribute)] @_ctor
    arguments: (argument_list . (_) [(identifier) (attribute) (string) (subscript) (binary_operator)] @deferred)))
  (#match? @_ctor "(^|\\.)TypeVar$"))
((assignment right: (call function: [(identifier) (attribute)] @_ctor
    arguments: (argument_list (keyword_argument name: (identifier) @_key value: (string (string_content) @embedded)))))
  (#match? @_ctor "(^|\\.)TypeVar$")
  (#eq? @_key "bound"))
((assignment right: (call function: [(identifier) (attribute)] @_ctor
    arguments: (argument_list . (_) (string (string_content) @embedded))))
  (#match? @_ctor "(^|\\.)TypeVar$"))
(constrained_type (type (string (string_content) @embedded)))

; A static method has no receiver, whatever other decorators the method has.
((decorated_definition (decorator (_) @_decor)
    definition: (function_definition parameters: (parameters . (identifier) @no-receiver)))
  (#eq? @_decor "staticmethod"))
((decorated_definition (decorator (_) @_decor)
    definition: (function_definition parameters: (parameters . (comment)+ . (identifier) @no-receiver)))
  (#eq? @_decor "staticmethod"))
((decorated_definition (decorator (_) @_decor)
    definition: (function_definition parameters: (parameters . (typed_parameter . (identifier) @no-receiver))))
  (#eq? @_decor "staticmethod"))
((decorated_definition (decorator (_) @_decor)
    definition: (function_definition parameters: (parameters . (comment)+ . (typed_parameter . (identifier) @no-receiver))))
  (#eq? @_decor "staticmethod"))

; A literal writes a value of a built-in class. The prefix of a string tells `str` from `bytes`,
; and a template string is neither.
((string (string_start) @_start) @literal
  (#match? @_start "^[rRuUfF]*[\"']")
  (#set! literal.class "str"))
((string (string_start) @_start) @literal
  (#match? @_start "^[rR]?[bB]")
  (#set! literal.class "bytes"))
((concatenated_string . (string (string_start) @_start)) @literal
  (#match? @_start "^[rRuUfF]*[\"']")
  (#set! literal.class "str"))
((concatenated_string . (string (string_start) @_start)) @literal
  (#match? @_start "^[rR]?[bB]")
  (#set! literal.class "bytes"))
((integer) @literal
  (#not-match? @literal "[jJ]$")
  (#set! literal.class "int"))
((float) @literal
  (#not-match? @literal "[jJ]$")
  (#set! literal.class "float"))
([(true) (false)] @literal (#set! literal.class "bool"))
([(list) (list_comprehension)] @literal (#set! literal.class "list"))
([(dictionary) (dictionary_comprehension)] @literal (#set! literal.class "dict"))
([(set) (set_comprehension)] @literal (#set! literal.class "set"))

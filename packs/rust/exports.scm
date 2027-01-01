; What this code gives to Python through PyO3. The engine reads these captures only in a project
; whose manifests build a native module. `pack.toml` names this file under `[exports]`.

; What an attribute says.
((attribute_item (attribute [(identifier) (scoped_identifier)] @_head)) @native.mark
  (#match? @_head "(^|::)pyclass$") (#set! native.mark "class"))
((attribute_item (attribute [(identifier) (scoped_identifier)] @_head)) @native.mark
  (#match? @_head "(^|::)pymethods$") (#set! native.mark "methods"))
((attribute_item (attribute [(identifier) (scoped_identifier)] @_head)) @native.mark
  (#match? @_head "(^|::)pyfunction$") (#set! native.mark "function"))
((attribute_item (attribute [(identifier) (scoped_identifier)] @_head)) @native.mark
  (#match? @_head "(^|::)pymodule$") (#set! native.mark "module"))
((attribute_item (attribute (identifier) @_head)) @native.mark
  (#eq? @_head "new") (#set! native.mark "new"))
((attribute_item (attribute (identifier) @_head)) @native.mark
  (#eq? @_head "getter") (#set! native.mark "getter"))
((attribute_item (attribute (identifier) @_head)) @native.mark
  (#eq? @_head "setter") (#set! native.mark "setter"))
((attribute_item (attribute (identifier) @_head)) @native.mark
  (#eq? @_head "staticmethod") (#set! native.mark "static"))
((attribute_item (attribute (identifier) @_head)) @native.mark
  (#eq? @_head "classmethod") (#set! native.mark "class-method"))
((attribute_item (attribute (identifier) @_head)) @native.mark
  (#eq? @_head "classattr") (#set! native.mark "class-value"))
((attribute_item (attribute (identifier) @_head)) @native.mark
  (#eq? @_head "pymodule_export") (#set! native.mark "export"))
((attribute_item (attribute (identifier) @_head)) @native.mark
  (#eq? @_head "pymodule_init") (#set! native.mark "init"))

; A build decides whether the item is there, or whether Python sees it in this way.
((attribute_item (attribute [(identifier) (scoped_identifier)] @_head)) @native.mark
  (#eq? @_head "cfg") (#set! native.mark "condition"))
((attribute_item (attribute [(identifier) (scoped_identifier)] @_head arguments: (token_tree (identifier) @_adds)))
  @native.mark
  (#eq? @_head "cfg_attr")
  (#match? @_adds "^(pyclass|pymethods|pyfunction|pymodule|pyo3|new|getter|setter|staticmethod|classmethod|classattr)$")
  (#set! native.mark "condition"))

; What `cfg_attr` adds is there in some builds.
((attribute_item (attribute (identifier) @_head arguments: (token_tree (identifier) @_adds)))
  @native.mark
  (#eq? @_head "cfg_attr") (#eq? @_adds "pyclass") (#set! native.mark "class"))
((attribute_item (attribute (identifier) @_head arguments: (token_tree (identifier) @_adds)))
  @native.mark
  (#eq? @_head "cfg_attr") (#eq? @_adds "pymethods") (#set! native.mark "methods"))
((attribute_item (attribute (identifier) @_head arguments: (token_tree (identifier) @_adds)))
  @native.mark
  (#eq? @_head "cfg_attr") (#eq? @_adds "pyfunction") (#set! native.mark "function"))
((attribute_item (attribute (identifier) @_head arguments: (token_tree (identifier) @_adds)))
  @native.mark
  (#eq? @_head "cfg_attr") (#eq? @_adds "pymodule") (#set! native.mark "module"))
((attribute_item (attribute (identifier) @_head arguments: (token_tree (identifier) @_adds)))
  @native.mark
  (#eq? @_head "cfg_attr") (#eq? @_adds "new") (#set! native.mark "new"))
((attribute_item (attribute (identifier) @_head arguments: (token_tree (identifier) @_adds)))
  @native.mark
  (#eq? @_head "cfg_attr") (#eq? @_adds "getter") (#set! native.mark "getter"))
((attribute_item (attribute (identifier) @_head arguments: (token_tree (identifier) @_adds)))
  @native.mark
  (#eq? @_head "cfg_attr") (#eq? @_adds "setter") (#set! native.mark "setter"))
((attribute_item (attribute (identifier) @_head arguments: (token_tree (identifier) @_adds)))
  @native.mark
  (#eq? @_head "cfg_attr") (#eq? @_adds "staticmethod") (#set! native.mark "static"))
((attribute_item (attribute (identifier) @_head arguments: (token_tree (identifier) @_adds)))
  @native.mark
  (#eq? @_head "cfg_attr") (#eq? @_adds "classmethod") (#set! native.mark "class-method"))
((attribute_item (attribute (identifier) @_head arguments: (token_tree (identifier) @_adds)))
  @native.mark
  (#eq? @_head "cfg_attr") (#eq? @_adds "classattr") (#set! native.mark "class-value"))
((attribute_item (attribute (identifier) @_head
    arguments: (token_tree (identifier) @_adds . (token_tree (identifier) @_key))))
  @native.mark
  (#eq? @_head "cfg_attr") (#match? @_adds "^(pyo3|pyclass)$") (#match? @_key "^(get|set)$")
  (#set! native.mark "access"))
((attribute_item (attribute (identifier) @_head
    arguments: (token_tree (identifier) @_adds . (token_tree (identifier) @_key))))
  @native.mark
  (#eq? @_head "cfg_attr") (#match? @_adds "^(pyo3|pyclass)$") (#match? @_key "^(get_all|set_all)$")
  (#set! native.mark "access-all"))
((attribute_item (attribute (identifier) @_head
    arguments: (token_tree (identifier) @_adds . (token_tree (identifier) @_key))))
  @native.mark
  (#eq? @_head "cfg_attr") (#match? @_adds "^(pyo3|pyclass)$") (#match? @_key "^(extends)$")
  (#set! native.mark "extends"))
((attribute_item (attribute (identifier) @_head
    arguments: (token_tree (identifier) @_adds . (token_tree (identifier) @_key))))
  @native.mark
  (#eq? @_head "cfg_attr") (#match? @_adds "^(pyo3|pyclass)$") (#match? @_key "^(name|rename_all)$")
  (#set! native.mark "name"))

; The settings of the attributes.
((attribute_item (attribute [(identifier) (scoped_identifier)] @_head
    arguments: (token_tree (identifier) @_key . "=" . (string_literal (string_content) @native.value))))
  @native.mark
  (#match? @_head "(^|::)(pyo3|pyclass|pyfunction|pymodule)$") (#eq? @_key "name")
  (#set! native.mark "name"))
((attribute_item (attribute [(identifier) (scoped_identifier)] @_head
    arguments: (token_tree . (identifier) @native.value .))) @native.mark
  (#match? @_head "(^|::)(getter|setter)$") (#set! native.mark "name"))
((attribute_item (attribute [(identifier) (scoped_identifier)] @_head
    arguments: (token_tree (identifier) @_key . "=" . (string_literal (string_content) @native.value))))
  @native.mark
  (#match? @_head "(^|::)(pyo3|pyclass|pymethods)$") (#eq? @_key "rename_all")
  (#set! native.mark "rename-all"))
((attribute_item (attribute [(identifier) (scoped_identifier)] @_head arguments: (token_tree (identifier) @_key)))
  @native.mark
  (#match? @_head "(^|::)pyclass$") (#eq? @_key "extends") (#set! native.mark "extends"))
; A base that is written as a path has no value here: the class then has members that are not known.
((attribute_item (attribute [(identifier) (scoped_identifier)] @_head
    arguments: (token_tree (identifier) @_key . "=" . (identifier) @native.value . [")" ","])))
  @native.mark
  (#match? @_head "(^|::)pyclass$") (#eq? @_key "extends") (#set! native.mark "extends"))
((attribute_item (attribute [(identifier) (scoped_identifier)] @_head arguments: (token_tree (identifier) @_key)))
  @native.mark
  (#match? @_head "(^|::)(pyo3|pyclass)$") (#match? @_key "^(get|set)$") (#set! native.mark "access"))
((attribute_item (attribute [(identifier) (scoped_identifier)] @_head arguments: (token_tree (identifier) @_key)))
  @native.mark
  (#match? @_head "(^|::)pyclass$") (#match? @_key "^(get_all|set_all)$") (#set! native.mark "access-all"))

; The items that an attribute can stand before.
((struct_item name: (type_identifier) @native.name) @native.item (#set! native.item "class"))
((enum_item name: (type_identifier) @native.name) @native.item (#set! native.item "enum"))
((function_item name: (identifier) @native.name) @native.item (#set! native.item "function"))
((mod_item name: (identifier) @native.name body: (_)) @native.item (#set! native.item "module"))
((impl_item type: (_) @native.type) @native.item (#set! native.item "block"))
((field_declaration name: (field_identifier) @native.name) @native.item (#set! native.item "field"))
((enum_variant name: (identifier) @native.name body: (_)? @native.body) @native.item
  (#set! native.item "variant"))
((const_item name: (identifier) @native.name) @native.item (#set! native.item "value"))
((use_declaration) @native.item (#set! native.item "use"))
(((attribute_item) . [(expression_statement) (let_declaration)] @native.item)
  (#set! native.item "statement"))
((macro_invocation macro: (_) @_macro
    (token_tree . (identifier) . (identifier) @native.name)) @native.item
  (#match? @_macro "(^|::)create_exception$") (#set! native.item "exception"))
; A macro where items stand can add to a class that its text names.
([(source_file (macro_invocation) @native.item)
  (source_file (expression_statement (macro_invocation) @native.item))
  (declaration_list (macro_invocation) @native.item)]
  (#set! native.item "macro"))

; A parameter that holds a module.
((function_item parameters: (parameters
    (parameter pattern: (identifier) @native.param type: (_) @_type)))
  (#match? @_type "\\bPyModule\\b"))

; A new module, which another one can get as its submodule.
((let_declaration pattern: (identifier) @native.made
    value: [
      (call_expression function: (_) @_new
        arguments: (arguments (string_literal (string_content) @native.text)))
      (try_expression (call_expression function: (_) @_new
        arguments: (arguments (string_literal (string_content) @native.text))))
    ])
  (#match? @_new "(^|::)PyModule::new(_bound)?$"))

; What a module gets. A registration that no pattern here reads is an unknown one.
((call_expression
    function: (generic_function
      function: (field_expression value: (identifier) @native.on field: (field_identifier) @_method)
      type_arguments: (type_arguments . (_) .) @native.target)) @native.register
  (#eq? @_method "add_class") (#set! native.register "item"))
((call_expression
    function: (field_expression value: (identifier) @native.on field: (field_identifier) @_method)
    arguments: (arguments [
      (macro_invocation macro: (_) @_wrap (token_tree) @native.target)
      (try_expression (macro_invocation macro: (_) @_wrap (token_tree) @native.target))
    ])) @native.register
  (#match? @_method "^(add_function|add_wrapped)$") (#match? @_wrap "(^|::)wrap_pyfunction$")
  (#set! native.register "item"))
((call_expression
    function: (field_expression value: (identifier) @native.on field: (field_identifier) @_method)
    arguments: (arguments . (string_literal (string_content) @native.text) .
      (call_expression function: (generic_function
        function: (field_expression field: (field_identifier) @_get)
        type_arguments: (type_arguments . (_) .) @native.target)))) @native.register
  (#eq? @_method "add") (#match? @_get "^get_type(_bound)?$") (#set! native.register "item"))
((call_expression
    function: (field_expression value: (identifier) @native.on field: (field_identifier) @_method)
    arguments: (arguments . (string_literal (string_content) @native.text) . [
      (macro_invocation macro: (_) @_wrap (token_tree) @native.target)
      (try_expression (macro_invocation macro: (_) @_wrap (token_tree) @native.target))
    ])) @native.register
  (#eq? @_method "add") (#match? @_wrap "(^|::)wrap_pyfunction$")
  (#set! native.register "item"))
((call_expression
    function: (field_expression value: (identifier) @native.on field: (field_identifier) @_method)
    arguments: (arguments . [
      (identifier) @native.target
      (reference_expression value: (identifier) @native.target)
    ] .)) @native.register
  (#eq? @_method "add_submodule") (#set! native.register "submodule"))
((call_expression
    function: [
      (field_expression value: (identifier) @native.on field: (field_identifier) @_method)
      (generic_function function:
        (field_expression value: (identifier) @native.on field: (field_identifier) @_method))
    ]
    arguments: (arguments . (string_literal (string_content) @native.text)?)) @native.register
  (#match? @_method "^(add|add_class|add_function|add_wrapped|add_submodule|setattr)$")
  (#set! native.register "unknown"))

; A call that can pass a module on.
(call_expression function: (_) @native.callee arguments: (arguments (_)* @native.arg)) @native.call
(macro_invocation (token_tree (identifier) @native.arg)) @native.call

; Code that runs only sometimes.
[(if_expression) (match_expression) (for_expression) (while_expression) (loop_expression)
 (closure_expression)] @native.branch

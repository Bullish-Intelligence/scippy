; The native modules that a `setup.py` of setuptools-rust builds.
((call function: (identifier) @_call
    arguments: (argument_list . (string (string_content) @ext.target)
      . (string (string_content) @ext.path)))
  (#eq? @_call "RustExtension"))
((call function: (identifier) @_call
    arguments: (argument_list . (string (string_content) @ext.target)
      (keyword_argument name: (identifier) @_key value: (string (string_content) @ext.path))))
  (#eq? @_call "RustExtension") (#eq? @_key "path"))
((call function: (identifier) @_call
    arguments: (argument_list . (string (string_content) @ext.target)))
  (#eq? @_call "RustExtension"))
((call function: (identifier) @_call
    arguments: (argument_list
      (keyword_argument name: (identifier) @_key value: (string (string_content) @ext.target))))
  (#eq? @_call "RustExtension") (#eq? @_key "target"))
((call function: (identifier) @_call
    arguments: (argument_list
      (keyword_argument name: (identifier) @_target value: (string (string_content) @ext.target))
      (keyword_argument name: (identifier) @_path value: (string (string_content) @ext.path))))
  (#eq? @_call "RustExtension") (#eq? @_target "target") (#eq? @_path "path"))

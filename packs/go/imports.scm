; The package clause names the unit of the file.
(package_clause (package_identifier) @unit.name)

; An import without a name takes the package name of its target.
((import_spec !name
  path: (interpreted_string_literal (interpreted_string_literal_content) @import.module)) @import
  (#set! import.name "from-target"))
(import_spec
  name: (package_identifier) @import.name
  path: (interpreted_string_literal (interpreted_string_literal_content) @import.module)) @import
(import_spec
  name: (dot) @import.glob
  path: (interpreted_string_literal (interpreted_string_literal_content) @import.module)) @import

; The path of an import with a written name, `_` included, names the package too.
(import_spec
  name: (_)
  path: (interpreted_string_literal
    (interpreted_string_literal_content) @path.segment @path.module))

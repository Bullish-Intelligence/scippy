; The patterns of a match statement. A name alone binds. A dotted name reads. A keyword of a class
; pattern names a member of the class.

; Captures: `case x:`, `case [a, *rest]`, `case {"k": v}`, `case C(arg)`, `case C(field=name)`.
(case_pattern (dotted_name . (identifier) @name @definition.variable .))
(keyword_pattern (identifier) . (dotted_name . (identifier) @name @definition.variable .))
(case_pattern (as_pattern (case_pattern) . (identifier) @name @definition.variable))

; A dotted name reads: the class of a class pattern, or a constant. The engine joins the names of
; one path. A path of one name is a capture, or a class with no path.
(case_pattern (dotted_name (identifier) @dotted.segment) @dotted)
(class_pattern . (dotted_name (identifier) @dotted.segment) @dotted)
(keyword_pattern (identifier) . (dotted_name (identifier) @dotted.segment) @dotted)

; The keyword of a class pattern names a member of the class.
(class_pattern
  . (dotted_name) @reference.object
  (case_pattern (keyword_pattern . (identifier) @reference.member) @reference.qualified))

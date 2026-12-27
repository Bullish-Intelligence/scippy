// The right side of `:=` reads the outer names, also in the header of a statement.
package headers

type A struct{ F int }
type B struct{ G int }

func F(a A, b B, c chan A) {
	if a, b := b, a; a.G > 0 {
		_ = a.G
		_ = b.F
	}
	for a, b := b, a; a.G < 1; {
		_ = b.F
	}
	switch a, b := b, a; {
	case a.G > 0:
		_ = b.F
	}
	switch a, b := b, a; x := any(a).(type) {
	case B:
		_ = x.G
		_ = b.F
	}
	select {
	case v, c := <-c:
		_ = v.F
		_ = c
	}
}

// The name of a type switch is new in each clause.
func Switch(v any) {
	switch x := v; x := x.(type) {
	case A:
		_ = x.F
	case B:
		_ = x.G
	default:
		_ = x
	}
}

// And so can a local value, a parameter and a method.
package locals

type T struct{ Name int }
type U struct{ Name int }

type S struct{}

func (S) append(T) int { return 0 }

func Local(t T, s S) {
	new := func(T) U { return U{} }
	a := new(t)
	_ = a.Name
	make := new
	b := make(t)
	_ = b.Name
	_ = s.append(t)
}

func Parameter(append func(T, T) U) {
	c := append(T{}, T{})
	_ = c.Name
}

func Builtin() {
	p := new(T)
	_ = p.Name
	m := make(map[string]U)
	_ = m["a"].Name
	l := append([]T{}, T{})
	_ = l[0].Name
}

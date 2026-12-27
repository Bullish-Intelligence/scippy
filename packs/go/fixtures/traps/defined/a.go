// A defined type has the fields of the type that it is written as, at its own depth, and not
// the methods declared for that type.
package defined

type Inner struct{ Deep int }

func (Inner) P() {}

type U struct {
	Inner
	F int
}

func (U) M() {}

type T U
type T2 T

type X struct{}

func (X) M() {}
func (X) F() {}

type W struct{ X }

type S struct {
	T2
	W
}

func Fn(s S, t T2) {
	s.M()
	_ = s.F
	_ = t.F
	_ = t.Deep
	t.P()
}

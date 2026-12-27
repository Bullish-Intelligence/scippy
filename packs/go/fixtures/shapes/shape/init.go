package shape

func init() {}

func init() {}

func _() {}

func _() {}

const _ = 1

const _ = 2

var _ Named = (*Base)(nil)

var _ Named = (*Base)(nil)

type _ struct{ x int }

type _ struct{ x int }

func (Rect) _() {}

func first() {
	type pair struct{ a int }
	p := pair{a: 1}
	_ = p.a
}

func second() {
	type pair struct{ a int }
	p := pair{a: 2}
	_ = p.a
}

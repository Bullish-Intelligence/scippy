package embedded

type A = X
type P = *X

type ByAlias struct{ *A }
type ByPointerAlias struct{ P }

func G(a ByAlias, p ByPointerAlias) {
	a.M()
	p.M()
}

// A type parameter is no member of its type.
type Holder[V any] struct {
	X
	v V
}

func (h Holder[K]) V() {}

func H(h Holder[int]) {
	h.V()
	h.M()
}

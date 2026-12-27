// An embedded `error` and an embedded interface have their methods at the depth of the type
// that embeds them.
package embedded

type X struct{}

func (X) Error() int { return 0 }
func (X) M()         {}

type E struct{ X }

type J interface{ M() }
type I interface{ J }
type N interface{ interface{ M() } }

type Er error

type WithError struct {
	error
	E
}

type WithDefined struct {
	Er
	E
}

type WithInterface struct {
	I
	E
}

type WithUnnamed struct {
	N
	E
}

func F(a WithError, b WithDefined, c WithInterface, d WithUnnamed, k I) {
	_ = a.Error()
	_ = b.Error()
	c.M()
	d.M()
	k.M()
}

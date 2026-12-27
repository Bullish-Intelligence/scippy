// Functions of a package can have the names of built-in ones.
package builtins

type T struct{ Name int }

func (T) M() {}

type U struct{ Name int }

func new(T) U         { return U{} }
func make(T) U        { return U{} }
func append(a, b U) T { return T{} }

func Package(t T) {
	x := new(t)
	_ = x.Name
	y := make(t)
	_ = y.Name
	z := append(U{}, U{})
	_ = z.Name
	z.M()
}

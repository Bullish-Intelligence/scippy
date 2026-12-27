// A comment stands anywhere and is no part of the code around it.
package comments

type I interface{ M() }

type J struct{ F int }

func (J) M() {}

func F(i I) {
	switch v := i.(type) {
	case /* c */ J:
		v.M()
	case // c
		*J:
		v.M()
	}
	j /* a */, k /* b */ := J{}, J{}
	_ = j. /* c */ F
	_ = k. // d
		F
}

func (j * /* c */ J) N() { _ = j.F }

type L struct{ F int }

func (L) M() {}

// Several types give the name the type of the switched value, also with a comment between.
func G(i I) {
	switch v := i.(type) {
	case J, /* c */ *L:
		v.M()
	case /* c */ L, *J:
		v.M()
	}
}

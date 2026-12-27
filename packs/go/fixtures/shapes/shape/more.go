package shape

import "example.com/shapes/format"

type Config struct {
	Port   int
	Server struct {
		Port int
		Host string
	}
}

var defaults = []struct{ name string }{{name: "a"}}

var others = []struct{ name string }{{name: "b"}}

type Node[K comparable] struct {
	key  K
	next *Node[K]
}

func (n *Node[K]) Walk(k K) *Node[K] {
	if n.key == k {
		return n.next.Walk(k)
	}
	return n.next
}

type Alias = Rect

type Nodes []*Rect

type Index map[string][]Rect

type Grid [][]Rect

type Caller interface{ Call() (n int, err error) }

func literals() {
	_ = []Alias{{W: 1}}
	_ = Alias{H: 2}
	_ = []*Rect{{W: 1}}
	_ = map[string]Rect{"a": {W: 1}}
	_ = [][]Rect{{{W: 1}}}
	_ = Grid{{{W: 1}}}
	_ = Nodes{{W: 1}}
	key := "k"
	_ = map[string]int{key: 1}
	for _, d := range defaults {
		_ = d.name
	}
}

func named(ns Nodes, byName Index, c Config, u interface{ Usage() string }) {
	ns[0].Area()
	for _, n := range ns {
		n.Area()
	}
	byName["a"][0].Area()
	_ = c.Server.Port + c.Port
	_ = c.Server.Host
	u.Usage()
	var f func() (*Rect, *Base)
	r, b := f()
	r.Area()
	b.Name()
}

func results() (a, b *Rect, c *Base) { return }

func one() (r *Rect) { return }

func shadow() (format *Base) {
	_ = format.Label
	return
}

func signature(format *Rect) string { return format.Label }

func useResults() {
	x, y, z := results()
	x.Area()
	y.Area()
	z.Name()
	one().Area()
	fs := []func(int) int{}
	i := 0
	fs[i](i)
	for _, isSet := range []bool{true} {
		_ = isSet
	}
	var isSet bool
	for _, isSet = range []bool{true} {
		_ = isSet
	}
}

func typed(format *format.Missing) {
	_ = format
}

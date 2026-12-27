// Package forms holds the forms that other projects showed.
package forms

import (
	"github.com/example/labels"

	"example.com/shapes/format"
)

const Low, High = 1, 2

const hidden = "key"

type Logger interface{ Log() }

type Depth Logger

type Point struct{ X, Y int }

type Under Point

type Points []*Point

type Cloner interface{ Clone() int }

type Ranges map[Point]int

type Source func() ([]*Point, error)

func New[T any]() *Point { return nil }

func Pair[T, U any]() *Point { return nil }

type Iterator[K, V any] struct{ last K }

type Wrapper struct {
	Iterator[int, string]
}

func apply(func() *Point) {}

func use[T Cloner](x T, names func(format format.Style, other format.Style), d Depth, u Under) {
	x.Clone()
	d.Log()
	u.X = Low + High
	New[int]().X = 1
	p := Pair[int, bool]()
	p.Y = 2
	f := Pair[int, bool]
	q := f()
	q.X = 3
	apply(Pair[int, bool])
}

func literals() {
	const k, v = "a", "b"
	_, _ = k, v
	_ = Points{{X: 1}}
	_ = [][]Point{{{Y: 2}}}
	_ = map[string]Points{"a": {{X: 3}}}
	_ = labels.Set{hidden: "1", Shown: "2"}
	s := &struct{ A, B int }{}
	s.B = 1
	_ = Ranges{{X: 1}: 2}
}

func calls(next Source, more []Point) {
	found, _ := next()
	found[0].X = 1
	grown := append([]Point(nil), more...)
	grown[0].Y = 2
}

func scopes(v any) {
	var (
		format []format.Style
		other  int
	)
	_, _ = format, other
	switch c := v.(type) {
	case *Point:
		// A comment before the first statement.
		c.X = 1
	case interface{ Name() string }:
		c.Name()
	}
loop:
	for {
		if v == nil {
			continue loop
		}
		break loop
	}
}

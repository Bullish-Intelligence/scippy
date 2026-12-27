// Package shape holds the shapes.
package shape

import "example.com/shapes/format"

const (
	Sides = 4
	Unit  = "cm"
)

type Named interface {
	Name() string
}

type Shape interface {
	Named
	Area() float64
}

type Base struct {
	Label string
}

type Rect struct {
	Base
	W, H float64
}

type Rects []Rect

type Table map[string]*Rect

type Stack[T Named] struct {
	items []T
}

func (s *Stack[T]) Push(item T) {
	s.items = append(s.items, item)
}

func NewRect(w, h float64) *Rect {
	return &Rect{W: w, H: h, Base: Base{Label: "r"}}
}

func Both(w float64) (*Rect, error) {
	return NewRect(w, w), nil
}

func Total(shapes ...Shape) (sum float64) {
	for _, s := range shapes {
		sum += s.Area()
		_ = s.Name()
	}
	return sum
}

func Use(t Table, rects Rects) string {
	r, err := Both(Sides)
	if err != nil {
		return format.Error(err)
	}
	a, err := Both(1)
	r.Label = a.Base.Label
	for k, v := range t {
		_ = k + v.Name()
	}
	if found, ok := t["x"]; ok {
		return found.Label
	}
	list := []Rect{{W: 1}, {H: 2}}
	for i := range list {
		list[i].W++
	}
	for _, x := range list {
		x.Area()
	}
	p := new(Rect)
	p.Name()
	ch := make(chan *Rect)
	select {
	case got := <-ch:
		got.Area()
	}
	var v Shape = r
	switch s := v.(type) {
	case *Rect:
		s.W = 2
	case Named:
		s.Name()
	default:
		s.Area()
	}
	keys := map[string]int{Unit: 1}
	for key := range keys {
		_ = key
	}
	x := 1
	{
		x := x + 1
		_ = x
	}
	var other = missing.Call()
	_ = other
	return Unit
}

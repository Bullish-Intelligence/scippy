package shape_test

import (
	"testing"

	. "example.com/shapes/format"
	s "example.com/shapes/shape"
	_ "example.com/shapes/shape"
	"example.com/dep/widget/v2"
)

func TestRect(t *testing.T) {
	tests := []struct {
		name string
		rect *s.Rect
	}{
		{name: "one", rect: s.NewRect(1, 2)},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			if got := tt.rect.Area(); got != 2 {
				t.Fatal(Error(nil), s.Unit, widget.New())
			}
		})
	}
}

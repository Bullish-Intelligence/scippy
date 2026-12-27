package shape

func (r Rect) Area() float64 { return r.W * r.H }

func (b *Base) Name() string { return b.Label }

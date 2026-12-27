//go:build windows

package shape

func separator() string { return "\\" }

func Join() string { return separator() }

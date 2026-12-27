package format

// Error says what went wrong.
func Error(err error) string {
	if err == nil {
		return ""
	}
	return err.Error()
}

// Style is how to write.
type Style int

package format

// Error says what went wrong.
func Error(err error) string {
	if err == nil {
		return ""
	}
	return err.Error()
}

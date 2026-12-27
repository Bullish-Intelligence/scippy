package main

import "example.com/app/util"

type server struct{ port int }

func (s *server) run() { util.Start(s.port) }

func init() {}

func main() { (&server{port: 1}).run() }

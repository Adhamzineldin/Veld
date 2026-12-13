// Package loadtest measures the registry under load: publish and download
// latency and 50 concurrent requests, against an in-process server backed by
// the test PostgreSQL.
//
// The measurements are in load_test.go, behind the "loadtest" build tag, so
// the normal `go test ./...` run does not execute them. Run them with:
//
//	VELD_TEST_DSN=postgres://veld:veld@127.0.0.1:5432/veld?sslmode=disable \
//	  go test -tags loadtest -v -count=1 ./loadtest/
package loadtest

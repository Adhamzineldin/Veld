package server

import (
	"os"
	"regexp"
	"strings"
	"testing"
)

// Every route registered in server.go has a row in the API table of
// registry/README.md, so the table cannot fall behind the code.
func TestReadmeListsEveryRoute(t *testing.T) {
	src, err := os.ReadFile("server.go")
	if err != nil {
		t.Fatal(err)
	}
	readme, err := os.ReadFile("../../README.md")
	if err != nil {
		t.Fatal(err)
	}
	routes := regexp.MustCompile(`\{"((?:GET|POST|PATCH|PUT|DELETE) )/api/v1(/[^"?]*)"`).FindAllStringSubmatch(string(src), -1)
	if len(routes) < 30 {
		t.Fatalf("found %d routes in server.go, the pattern no longer matches", len(routes))
	}
	for _, m := range routes {
		row := "| `" + m[1] + m[2]
		if !strings.Contains(string(readme), row) {
			t.Errorf("registry/README.md has no API table row starting %q", row)
		}
	}
}

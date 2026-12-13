package main

import (
	"os"
	"strings"
	"testing"
)

// A VOLUME line makes Docker create an anonymous volume at every container
// recreate. Compose binds /data/packages explicitly, so none is declared.
func TestDockerfileDeclaresNoVolume(t *testing.T) {
	b, err := os.ReadFile("../../Dockerfile")
	if err != nil {
		t.Fatal(err)
	}
	for _, line := range strings.Split(string(b), "\n") {
		if strings.HasPrefix(strings.TrimSpace(line), "VOLUME") {
			t.Fatalf("Dockerfile declares %q", strings.TrimSpace(line))
		}
	}
}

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

// The govulncheck step must not fail the job: a failing step would skip the
// Rust client tests and the end-to-end test that follow it.
func TestCIGovulncheckStepIsAdvisory(t *testing.T) {
	b, err := os.ReadFile("../../../.github/workflows/ci.yml")
	if err != nil {
		t.Fatal(err)
	}
	_, rest, found := strings.Cut(string(b), "- name: Registry vulnerability scan (govulncheck)")
	if !found {
		t.Fatal("ci.yml has no govulncheck step")
	}
	step, _, _ := strings.Cut(rest, "\n      - name:")
	if !strings.Contains(step, "continue-on-error: true") {
		t.Fatal("the govulncheck step can fail the job")
	}
}

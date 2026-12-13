package main

import (
	"os"
	"regexp"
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

// The govulncheck step must fail the job when it finds a reachable
// vulnerability, so it carries no continue-on-error.
func TestCIGovulncheckStepFailsTheJob(t *testing.T) {
	b, err := os.ReadFile("../../../.github/workflows/ci.yml")
	if err != nil {
		t.Fatal(err)
	}
	_, rest, found := strings.Cut(string(b), "- name: Registry vulnerability scan (govulncheck)")
	if !found {
		t.Fatal("ci.yml has no govulncheck step")
	}
	step, _, _ := strings.Cut(rest, "\n      - name:")
	if strings.Contains(step, "continue-on-error") {
		t.Fatal("the govulncheck step is advisory: it must fail the job")
	}
	if !strings.Contains(step, "govulncheck@") {
		t.Fatal("the step does not run govulncheck")
	}
}

// The Dockerfile builder image and go.mod name the same Go release.
func TestDockerfileGoMatchesGoMod(t *testing.T) {
	mod, err := os.ReadFile("../../go.mod")
	if err != nil {
		t.Fatal(err)
	}
	m := regexp.MustCompile(`(?m)^go (\S+)\r?$`).FindSubmatch(mod)
	if m == nil {
		t.Fatal("go.mod has no go line")
	}
	df, err := os.ReadFile("../../Dockerfile")
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(df), "FROM golang:"+string(m[1])+"-alpine") {
		t.Fatalf("Dockerfile builder image does not match go.mod go %s", m[1])
	}
}

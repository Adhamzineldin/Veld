package main

import (
	"bytes"
	"strings"
	"testing"
)

func TestReadPasswordStripsOnlyTheLineEnding(t *testing.T) {
	cases := map[string]string{
		"correct horse\n":   "correct horse",
		"correct horse\r\n": "correct horse",
		"  spaced  \n":      "  spaced  ",
		"no-newline":        "no-newline",
	}
	for in, want := range cases {
		got, err := readPassword(strings.NewReader(in))
		if err != nil || got != want {
			t.Errorf("readPassword(%q) = %q, %v; want %q", in, got, err, want)
		}
	}
}

func TestReadPasswordRefusesEmptyInput(t *testing.T) {
	for _, in := range []string{"", "\n", "\r\n"} {
		if got, err := readPassword(strings.NewReader(in)); err == nil {
			t.Errorf("readPassword(%q) = %q, want an error", in, got)
		}
	}
}

func TestCreateUserNeedsFlagsBeforeTouchingTheDatabase(t *testing.T) {
	var out, errOut bytes.Buffer
	err := run([]string{"admin", "create-user", "--username", "ops"}, strings.NewReader("pw\n"), &out, &errOut)
	if err == nil || !strings.Contains(err.Error(), "--email") {
		t.Fatalf("missing --email: got %v", err)
	}
}

func TestUnknownCommandIsAnError(t *testing.T) {
	var out, errOut bytes.Buffer
	if err := run([]string{"frobnicate"}, nil, &out, &errOut); err == nil {
		t.Fatal("unknown command accepted")
	}
	if err := run([]string{"admin"}, nil, &out, &errOut); err == nil {
		t.Fatal("bare admin accepted")
	}
}

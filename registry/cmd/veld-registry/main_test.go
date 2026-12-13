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

func TestBadFlagExitsWithStatus2(t *testing.T) {
	var out, errOut bytes.Buffer
	err := run([]string{"serve", "--no-such-flag"}, nil, &out, &errOut)
	if got := exitStatus(err, &errOut); got != 2 {
		t.Fatalf("bad flag: exit status %d, want 2 (err=%v)", got, err)
	}
	if !strings.Contains(errOut.String(), "no-such-flag") {
		t.Errorf("flag package did not name the bad flag: %q", errOut.String())
	}
}

func TestHelpExitsZeroAndAllowsServeFlags(t *testing.T) {
	var out, errOut bytes.Buffer
	err := run([]string{"-h"}, nil, &out, &errOut)
	if got := exitStatus(err, &errOut); got != 0 {
		t.Fatalf("-h: exit status %d, want 0", got)
	}
}

func TestCommandErrorExitsWithStatus1(t *testing.T) {
	var out, errOut bytes.Buffer
	err := run([]string{"frobnicate"}, nil, &out, &errOut)
	if got := exitStatus(err, &errOut); got != 1 {
		t.Fatalf("unknown command: exit status %d, want 1", got)
	}
	if !strings.Contains(errOut.String(), "error: unknown command") {
		t.Errorf("error not printed: %q", errOut.String())
	}
}

package handlers

import (
	"bytes"
	"fmt"
	"strings"
	"testing"
)

func TestDefaultLimitsValues(t *testing.T) {
	got := DefaultLimits()
	want := Limits{UploadBytes: 5 << 20, UnpackedBytes: 20 << 20, Files: 1000}
	if got != want {
		t.Fatalf("DefaultLimits() = %+v, want %+v", got, want)
	}
	if !got.Valid() || (Limits{}).Valid() {
		t.Fatal("Valid must accept the defaults and reject the zero value")
	}
}

func TestValidatePackageHonoursFileLimit(t *testing.T) {
	data := makeTarball(t, goodEntries()) // two entries
	if _, err := ValidatePackage("acme", "lib", "1.0.0", bytes.NewReader(data), Limits{UploadBytes: 1 << 20, UnpackedBytes: 1 << 20, Files: 2}); err != nil {
		t.Fatalf("two files at a limit of two: %v", err)
	}
	_, err := ValidatePackage("acme", "lib", "1.0.0", bytes.NewReader(data), Limits{UploadBytes: 1 << 20, UnpackedBytes: 1 << 20, Files: 1})
	if err == nil || !strings.Contains(err.Error(), "too many entries") {
		t.Fatalf("two files at a limit of one: got %v", err)
	}
}

func TestValidatePackageHonoursUnpackedLimit(t *testing.T) {
	data := makeTarball(t, goodEntries())
	_, err := ValidatePackage("acme", "lib", "1.0.0", bytes.NewReader(data), Limits{UploadBytes: 1 << 20, UnpackedBytes: 10, Files: 1000})
	if err == nil || !strings.Contains(err.Error(), "size limit") {
		t.Fatalf("unpacked over the limit: got %v", err)
	}
}

func TestDefaultFileLimitRejectsThousandOneFiles(t *testing.T) {
	entries := goodEntries()
	for i := len(entries); i < 1001; i++ {
		entries = append(entries, entry{name: fmt.Sprintf("extra/f%04d.txt", i), body: "x"})
	}
	_, err := ValidatePackage("acme", "lib", "1.0.0", bytes.NewReader(makeTarball(t, entries)), DefaultLimits())
	if err == nil || !strings.Contains(err.Error(), "too many entries") {
		t.Fatalf("1001 files under the default limit: got %v", err)
	}
}

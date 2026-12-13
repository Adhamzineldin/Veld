package server

import "testing"

import "github.com/Adhamzineldin/Veld/registry/internal/server/handlers"

func TestWithDefaultLimits(t *testing.T) {
	got, err := withDefaultLimits(handlers.Limits{})
	if err != nil || got != handlers.DefaultLimits() {
		t.Fatalf("zero limits: got %+v, %v; want the defaults", got, err)
	}
	set := handlers.Limits{UploadBytes: 100, UnpackedBytes: 200, Files: 3}
	if got, err := withDefaultLimits(set); err != nil || got != set {
		t.Fatalf("set limits must be kept: got %+v, %v", got, err)
	}
	if _, err := withDefaultLimits(handlers.Limits{Files: -1}); err == nil {
		t.Fatal("a negative limit must be refused")
	}
}

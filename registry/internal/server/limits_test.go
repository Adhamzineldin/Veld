package server

import (
	"math"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/handlers"
)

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

// A limit near MaxInt64 would overflow the +1 and +1 MB arithmetic in the
// publish path, so every limit is capped and anything above the cap is refused.
func TestWithDefaultLimitsRefusesValuesAboveTheCap(t *testing.T) {
	for name, l := range map[string]handlers.Limits{
		"upload":   {UploadBytes: math.MaxInt64},
		"unpacked": {UnpackedBytes: math.MaxInt64},
		"files":    {Files: math.MaxInt32},
	} {
		if _, err := withDefaultLimits(l); err == nil {
			t.Fatalf("%s limit above the cap must be refused: %+v", name, l)
		}
	}
	atCap := handlers.Limits{UploadBytes: handlers.MaxLimitBytes, UnpackedBytes: handlers.MaxLimitBytes, Files: handlers.MaxLimitFiles}
	if got, err := withDefaultLimits(atCap); err != nil || got != atCap {
		t.Fatalf("limits at the cap must be kept: got %+v, %v", got, err)
	}
}

// A negative organization quota is refused before the database is opened.
func TestNewRefusesANegativeOrgQuota(t *testing.T) {
	_, err := New(Config{JWTSecret: "0123456789abcdef", OrgQuotaBytes: -1})
	if err == nil {
		t.Fatal("a negative organization quota must be refused")
	}
}

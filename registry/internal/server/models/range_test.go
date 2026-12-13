package models

import "testing"

// Cases follow Cargo's VersionReq, which the Rust client resolves with.
func TestRangeMatchesLikeCargo(t *testing.T) {
	cases := []struct {
		rng     string
		version string
		want    bool
	}{
		{"^1.2.3", "1.9.0", true},
		{"^1.2.3", "2.0.0", false},
		{"^1.2.3", "1.2.2", false},
		{"1.2", "1.9.9", true}, // a bare version is a caret range
		{"1.2", "2.0.0", false},
		{"1", "1.9.9", true},
		{"1", "2.0.0", false},
		{"^0.2.3", "0.2.9", true},
		{"^0.2.3", "0.3.0", false},
		{"^0.0.3", "0.0.3", true},
		{"^0.0.3", "0.0.4", false},
		{"^0.0", "0.0.9", true},
		{"^0.0", "0.1.0", false},
		{"~1.2.3", "1.2.9", true},
		{"~1.2.3", "1.3.0", false},
		{"~1", "1.9.0", true},
		{"~1", "2.0.0", false},
		{"1.*", "1.5.0", true},
		{"1.*", "2.0.0", false},
		{"1.2.*", "1.2.7", true},
		{"1.2.*", "1.3.0", false},
		{">1", "1.9.9", false},
		{">1", "2.0.0", true},
		{">1.2.3", "1.2.3", false},
		{">1.2.3", "1.2.4", true},
		{">=1.2", "1.2.0", true},
		{"<1", "0.9.9", true},
		{"<1", "1.0.0", false},
		{"<=1.2", "1.2.9", true},
		{"<=1.2", "1.3.0", false},
		{"<=1.2.3", "1.2.3", true},
		{"=1.2.3", "1.2.3", true},
		{"=1.2.3", "1.2.4", false},
		{">=1.0.0, <2", "1.5.0", true},
		{">=1.0.0, <2", "2.0.0", false},
		{"<2.0.0", "1.99.0", true},
		{"*", "9.9.9", true},
		{"*", "2.0.0-rc.1", false},          // pre-releases need a comparator that names one
		{"^1.0.0", "1.0.1-rc.1", false},     // ...of the same major.minor.patch
		{"^1.0.0-beta", "1.0.0-rc.1", true}, // a comparator that names one lets them match
		{"^1.0.0-beta", "1.0.0", true},
		{"^1.0.0-beta", "1.0.1-rc.1", false},
	}
	for _, tc := range cases {
		r, err := ParseRange(tc.rng)
		if err != nil {
			t.Fatalf("ParseRange(%q): %v", tc.rng, err)
		}
		if got := r.Matches(tc.version); got != tc.want {
			t.Errorf("%q matches %s = %v, want %v", tc.rng, tc.version, got, tc.want)
		}
	}
}

func TestParseRangeRejects(t *testing.T) {
	for _, bad := range []string{"", "   ", "latest", "1.2.3.4", "x", "1.*.3", "*.1", ">=1-", ">1.2-rc", "^1.*-rc", "~>1", ">=1.a"} {
		if _, err := ParseRange(bad); err == nil {
			t.Errorf("ParseRange(%q) accepted, want an error", bad)
		}
	}
}

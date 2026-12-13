package main

import "testing"

func TestBoolSettingPrefersAValidEnvironmentValue(t *testing.T) {
	cases := []struct {
		env      string
		fromFile bool
		want     bool
	}{
		{"", false, false},
		{"", true, true},
		{"true", false, true},
		{"0", true, false},
		{"maybe", true, true}, // invalid: the file value wins
		{"maybe", false, false},
	}
	for _, tc := range cases {
		t.Setenv("VERSION_CHECK_ENFORCE_TEST", tc.env)
		if got := boolSetting("VERSION_CHECK_ENFORCE_TEST", tc.fromFile); got != tc.want {
			t.Errorf("env %q file %v = %v, want %v", tc.env, tc.fromFile, got, tc.want)
		}
	}
}

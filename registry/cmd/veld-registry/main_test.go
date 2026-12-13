package main

import (
	"reflect"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/ratelimit"
)

func TestEnvLimitsOverrideTheFileAndRejectBadValues(t *testing.T) {
	t.Setenv("RATE_LOGIN_PER_IP", "3")
	got, err := envLimits(ratelimit.Limits{PublishPerToken: 7})
	if err != nil {
		t.Fatal(err)
	}
	if got.LoginPerIP != 3 || got.PublishPerToken != 7 {
		t.Fatalf("envLimits = %+v; env must win and the file must stay for unset names", got)
	}

	t.Setenv("RATE_LOGIN_PER_IP", "many")
	if _, err := envLimits(ratelimit.Limits{}); err == nil {
		t.Fatal("a non-numeric rate limit was accepted")
	}
	t.Setenv("RATE_LOGIN_PER_IP", "0")
	if _, err := envLimits(ratelimit.Limits{}); err == nil {
		t.Fatal("a zero rate limit was accepted")
	}
}

func TestTrustedProxiesEnvWinsOverTheFile(t *testing.T) {
	t.Setenv("TRUSTED_PROXIES", " 10.0.0.1 , 172.16.0.0/12,, ")
	got := trustedProxies([]string{"192.0.2.1"})
	if want := []string{"10.0.0.1", "172.16.0.0/12"}; !reflect.DeepEqual(got, want) {
		t.Fatalf("trustedProxies = %v, want %v", got, want)
	}
	t.Setenv("TRUSTED_PROXIES", "")
	if got := trustedProxies([]string{"192.0.2.1"}); !reflect.DeepEqual(got, []string{"192.0.2.1"}) {
		t.Fatalf("file list not used: %v", got)
	}
}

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

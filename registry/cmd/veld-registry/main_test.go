package main

import (
	"bytes"
	"io"
	"reflect"
	"strings"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/ratelimit"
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

// A negative count in the config file would refuse every request of that kind,
// so it stops start-up with a message naming the key, like a bad RATE_* value.
func TestServeConfigRejectsNegativeFileRateLimits(t *testing.T) {
	for _, key := range []string{
		"login_per_ip_per_minute", "login_failures_per_account", "register_per_ip_per_hour",
		"two_factor_failures_per_account", "tokens_per_account_per_hour", "publish_per_token_per_hour",
	} {
		t.Run(key, func(t *testing.T) {
			args := runCase(t, settingCase{file: `{"dsn":"d","secret":"0123456789abcdef","rate_limits":{"` + key + `":-1}}`})
			_, err := serveConfig(args, io.Discard)
			if err == nil || !strings.Contains(err.Error(), key) {
				t.Fatalf("serveConfig = %v, want an error naming %s", err, key)
			}
		})
	}
}

// The resend-verification limit is set by RATE_RESEND_VERIFICATION, with the
// same rules as the other RATE_* variables.
func TestResendVerificationLimitComesFromTheEnvironment(t *testing.T) {
	t.Setenv("RATE_RESEND_VERIFICATION", "9")
	got, err := envLimits(ratelimit.Limits{})
	if err != nil || got.ResendVerification != 9 {
		t.Fatalf("envLimits = %+v, %v; want ResendVerification 9", got, err)
	}
	t.Setenv("RATE_RESEND_VERIFICATION", "0")
	if _, err := envLimits(ratelimit.Limits{}); err == nil {
		t.Fatal("a zero resend limit was accepted")
	}
}

// A negative limit in the config file is a start-up error, not a registry
// that refuses every login or registration.
func TestNegativeFileRateLimitIsAStartupError(t *testing.T) {
	bad := map[string]ratelimit.Limits{
		"login_failures_per_account":      {LoginFailures: -1},
		"register_per_ip_per_hour":        {RegisterPerIP: -5},
		"publish_per_token_per_hour":      {PublishPerToken: -1},
		"tokens_per_account_per_hour":     {TokensPerAccount: -1},
		"login_per_ip_per_minute":         {LoginPerIP: -2},
		"two_factor_failures_per_account": {TwoFactorFailures: -3},
	}
	for key, l := range bad {
		_, err := envLimits(l)
		if err == nil || !strings.Contains(err.Error(), key) {
			t.Errorf("%s negative: err = %v, want an error naming the key", key, err)
		}
	}
	if _, err := envLimits(ratelimit.Limits{}); err != nil {
		t.Fatalf("zero (use the default) must stay valid: %v", err)
	}
}

// The resend-verification limit can be set in the config file as well, and the
// environment variable still wins over it.
func TestResendVerificationLimitComesFromTheConfigFile(t *testing.T) {
	args := runCase(t, settingCase{file: `{"dsn":"d","secret":"0123456789abcdef","rate_limits":{"resend_verification_per_account_per_hour":7}}`})
	cfg, err := serveConfig(args, io.Discard)
	if err != nil || cfg.RateLimits.ResendVerification != 7 {
		t.Fatalf("serveConfig = %+v, %v; want ResendVerification 7", cfg.RateLimits, err)
	}
	args = runCase(t, settingCase{
		file: `{"dsn":"d","secret":"0123456789abcdef","rate_limits":{"resend_verification_per_account_per_hour":7}}`,
		env:  map[string]string{"RATE_RESEND_VERIFICATION": "3"},
	})
	cfg, err = serveConfig(args, io.Discard)
	if err != nil || cfg.RateLimits.ResendVerification != 3 {
		t.Fatalf("serveConfig = %+v, %v; want ResendVerification 3 from the environment", cfg.RateLimits, err)
	}
}

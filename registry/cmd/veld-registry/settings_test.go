package main

import (
	"reflect"
	"testing"
)

func i64(v int64) *int64 { return &v }

// Each setting resolves as: the flag when it was given, then the environment
// variable, then the config file, then the default.
func TestPickInt64Precedence(t *testing.T) {
	cases := []struct {
		name    string
		flagSet bool
		flagVal int64
		env     string
		file    *int64
		def     int64
		want    int64
	}{
		{"flag beats env and file", true, 1, "2", i64(3), 4, 1},
		{"env beats file", false, 0, "2", i64(3), 4, 2},
		{"file beats default", false, 0, "", i64(3), 4, 3},
		{"default when nothing is set", false, 0, "", nil, 4, 4},
		{"a zero file value is still a value", false, 0, "", i64(0), 4, 0},
		{"flag given as zero still wins", true, 0, "2", nil, 4, 0},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			t.Setenv("VELD_TEST_NUM", c.env)
			got, err := pickInt64(c.flagSet, c.flagVal, "VELD_TEST_NUM", c.file, c.def)
			if err != nil || got != c.want {
				t.Fatalf("got %d, %v; want %d", got, err, c.want)
			}
		})
	}
}

// A value that is not a whole number is an error, never a silent default.
func TestPickInt64RefusesANonNumericEnv(t *testing.T) {
	t.Setenv("VELD_TEST_NUM", "abc")
	if _, err := pickInt64(false, 0, "VELD_TEST_NUM", nil, 4); err == nil {
		t.Fatal("ORG_QUOTA_BYTES=abc must be an error")
	}
	if got, err := pickInt64(true, 7, "VELD_TEST_NUM", nil, 4); err != nil || got != 7 {
		t.Fatalf("a flag must win over a bad env value: got %d, %v", got, err)
	}
}

func TestPackageLimitsPrecedence(t *testing.T) {
	t.Setenv("MAX_UPLOAD_BYTES", "100")
	t.Setenv("MAX_UNPACKED_BYTES", "")
	t.Setenv("MAX_PACKAGE_FILES", "")
	fc := fileConfig{MaxUnpackedBytes: i64(200), MaxPackageFiles: i64(3)}

	got, err := packageLimits(map[string]bool{"max-upload-bytes": true}, limitFlags{upload: 50}, fc)
	if err != nil {
		t.Fatal(err)
	}
	if got.UploadBytes != 50 || got.UnpackedBytes != 200 || got.Files != 3 {
		t.Fatalf("flag, file and file values: got %+v", got)
	}
	got, err = packageLimits(map[string]bool{}, limitFlags{}, fc)
	if err != nil || got.UploadBytes != 100 {
		t.Fatalf("env must beat the file: got %+v, %v", got, err)
	}
}

func TestPackageLimitsRefusesANonNumericEnv(t *testing.T) {
	t.Setenv("MAX_PACKAGE_FILES", "many")
	t.Setenv("MAX_UPLOAD_BYTES", "")
	t.Setenv("MAX_UNPACKED_BYTES", "")
	if _, err := packageLimits(map[string]bool{}, limitFlags{}, fileConfig{}); err == nil {
		t.Fatal("MAX_PACKAGE_FILES=many must be an error")
	}
}

func TestRegistrationSettings(t *testing.T) {
	cases := []struct {
		name        string
		set         map[string]bool
		flags       registrationFlags
		env         map[string]string
		fc          fileConfig
		wantMode    string
		wantDomains []string
	}{
		{"closed by default", map[string]bool{}, registrationFlags{}, nil, fileConfig{}, "closed", nil},
		{"env sets the mode", map[string]bool{}, registrationFlags{}, map[string]string{"REGISTRATION_MODE": "open"}, fileConfig{}, "open", nil},
		{"file sets the mode when env is empty", map[string]bool{}, registrationFlags{}, nil, fileConfig{Registration: "domain", RegistrationDomains: []string{"acme.com"}}, "domain", []string{"acme.com"}},
		{"env beats file", map[string]bool{}, registrationFlags{}, map[string]string{"REGISTRATION_MODE": "open"}, fileConfig{Registration: "domain"}, "open", nil},
		{"flag beats env", map[string]bool{"registration": true}, registrationFlags{mode: "closed"}, map[string]string{"REGISTRATION_MODE": "open"}, fileConfig{}, "closed", nil},
		{"env domains split and trimmed", map[string]bool{}, registrationFlags{}, map[string]string{"REGISTRATION_DOMAINS": " acme.com, ,corp.io "}, fileConfig{}, "closed", []string{"acme.com", "corp.io"}},
		{"flag domains beat env", map[string]bool{"registration-domains": true}, registrationFlags{domains: "a.io"}, map[string]string{"REGISTRATION_DOMAINS": "b.io"}, fileConfig{}, "closed", []string{"a.io"}},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			for _, k := range []string{"REGISTRATION_MODE", "REGISTRATION_DOMAINS"} {
				t.Setenv(k, c.env[k])
			}
			mode, domains := registrationSettings(c.set, c.flags, c.fc)
			if mode != c.wantMode || !reflect.DeepEqual(domains, c.wantDomains) {
				t.Fatalf("got mode %q domains %v; want %q %v", mode, domains, c.wantMode, c.wantDomains)
			}
		})
	}
}

func TestDefaultOrgQuotaIsOneGigabyte(t *testing.T) {
	if defaultOrgQuotaBytes != 1<<30 {
		t.Fatalf("default org quota %d, want 1 GiB", defaultOrgQuotaBytes)
	}
}

package main

import (
	"io"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server"
)

// allEnv lists every environment variable the registry reads. The matrix test
// clears them all first so the machine's own environment cannot leak in.
var allEnv = []string{
<<<<<<< HEAD
	"VELD_CONFIG", "VELD_ADDR", "VELD_DSN", "VELD_STORAGE", "VELD_SECRET", "VELD_BASE_URL",
=======
	"VELD_ADDR", "VELD_DSN", "VELD_STORAGE", "VELD_SECRET", "VELD_TOTP_KEY", "VELD_BASE_URL",
>>>>>>> r2/auth
	"CORS_ALLOWED_ORIGINS", "TRUSTED_PROXIES", "VERSION_CHECK_ENFORCE",
	"REGISTRATION_MODE", "REGISTRATION_DOMAINS",
	"MAX_UPLOAD_BYTES", "MAX_UNPACKED_BYTES", "MAX_PACKAGE_FILES", "ORG_QUOTA_BYTES",
	"RATE_LOGIN_PER_IP", "RATE_LOGIN_FAILURES", "RATE_REGISTER_PER_IP",
	"RATE_2FA_FAILURES", "RATE_TOKENS_PER_ACCOUNT", "RATE_PUBLISH_PER_TOKEN", "RATE_RESEND_VERIFICATION",
	"SMTP_HOST", "SMTP_PORT", "SMTP_USERNAME", "SMTP_PASSWORD", "SMTP_FROM",
}

type settingCase struct {
	name string
	// via is how the setting is given: "flag", "env" or "file".
	via  string
	args []string
	env  map[string]string
	file string // registry.config.json body
	got  func(server.Config) any
	want any
}

// settingCases gives every setting at least one case per route it has.
func settingCases() []settingCase {
	str := func(f func(c server.Config) string) func(server.Config) any {
		return func(c server.Config) any { return f(c) }
	}
	c := []settingCase{
		{"addr", "flag", []string{"--addr", ":1"}, nil, "", str(func(c server.Config) string { return c.Addr }), ":1"},
		{"addr", "env", nil, map[string]string{"VELD_ADDR": ":2"}, "", str(func(c server.Config) string { return c.Addr }), ":2"},
		{"addr", "file", nil, nil, `{"addr":":3"}`, str(func(c server.Config) string { return c.Addr }), ":3"},
		{"dsn", "flag", []string{"--dsn", "d1"}, nil, "", str(func(c server.Config) string { return c.DSN }), "d1"},
		{"dsn", "env", nil, map[string]string{"VELD_DSN": "d2"}, "", str(func(c server.Config) string { return c.DSN }), "d2"},
		{"dsn", "file", nil, nil, `{"dsn":"d3"}`, str(func(c server.Config) string { return c.DSN }), "d3"},
		{"storage", "flag", []string{"--storage", "s1"}, nil, "", str(func(c server.Config) string { return c.StoragePath }), "s1"},
		{"storage", "env", nil, map[string]string{"VELD_STORAGE": "s2"}, "", str(func(c server.Config) string { return c.StoragePath }), "s2"},
		{"storage", "file", nil, nil, `{"storage":"s3"}`, str(func(c server.Config) string { return c.StoragePath }), "s3"},
		{"secret", "flag", []string{"--secret", "k1"}, nil, "", str(func(c server.Config) string { return c.JWTSecret }), "k1"},
		{"secret", "env", nil, map[string]string{"VELD_SECRET": "k2"}, "", str(func(c server.Config) string { return c.JWTSecret }), "k2"},
		{"secret", "file", nil, nil, `{"secret":"k3"}`, str(func(c server.Config) string { return c.JWTSecret }), "k3"},
		{"totp key", "flag", []string{"--totp-key", "t1"}, nil, "", str(func(c server.Config) string { return c.TOTPKey }), "t1"},
		{"totp key", "env", nil, map[string]string{"VELD_TOTP_KEY": "t2"}, "", str(func(c server.Config) string { return c.TOTPKey }), "t2"},
		{"totp key", "file", nil, nil, `{"totp_key":"t3"}`, str(func(c server.Config) string { return c.TOTPKey }), "t3"},
		{"base url", "env", nil, map[string]string{"VELD_BASE_URL": "https://e"}, "", str(func(c server.Config) string { return c.BaseURL }), "https://e"},
		{"base url", "file", nil, nil, `{"base_url":"https://f"}`, str(func(c server.Config) string { return c.BaseURL }), "https://f"},
		{"cors", "flag", []string{"--cors-allowed-origins", "https://a, https://b"}, nil, "", func(c server.Config) any { return c.CORSAllowedOrigins }, []string{"https://a", "https://b"}},
		{"cors", "env", nil, map[string]string{"CORS_ALLOWED_ORIGINS": "https://c"}, "", func(c server.Config) any { return c.CORSAllowedOrigins }, []string{"https://c"}},
		{"cors", "file", nil, nil, `{"cors_allowed_origins":["https://d"]}`, func(c server.Config) any { return c.CORSAllowedOrigins }, []string{"https://d"}},
		{"trusted proxies", "env", nil, map[string]string{"TRUSTED_PROXIES": "10.0.0.1, 172.30.10.0/24"}, "", func(c server.Config) any { return c.TrustedProxies }, []string{"10.0.0.1", "172.30.10.0/24"}},
		{"trusted proxies", "file", nil, nil, `{"trusted_proxies":["192.0.2.1"]}`, func(c server.Config) any { return c.TrustedProxies }, []string{"192.0.2.1"}},
		{"version check", "env", nil, map[string]string{"VERSION_CHECK_ENFORCE": "true"}, "", func(c server.Config) any { return c.EnforceVersionCheck }, true},
		{"version check", "file", nil, nil, `{"version_check_enforce":true}`, func(c server.Config) any { return c.EnforceVersionCheck }, true},
		{"registration mode", "flag", []string{"--registration", "open"}, nil, "", str(func(c server.Config) string { return c.Registration.Mode }), "open"},
		{"registration mode", "env", nil, map[string]string{"REGISTRATION_MODE": "domain"}, "", str(func(c server.Config) string { return c.Registration.Mode }), "domain"},
		{"registration mode", "file", nil, nil, `{"registration":"open"}`, str(func(c server.Config) string { return c.Registration.Mode }), "open"},
		{"registration mode default", "file", nil, nil, `{}`, str(func(c server.Config) string { return c.Registration.Mode }), "closed"},
		{"registration domains", "flag", []string{"--registration-domains", "a.io,b.io"}, nil, "", func(c server.Config) any { return c.Registration.Domains }, []string{"a.io", "b.io"}},
		{"registration domains", "env", nil, map[string]string{"REGISTRATION_DOMAINS": "c.io"}, "", func(c server.Config) any { return c.Registration.Domains }, []string{"c.io"}},
		{"registration domains", "file", nil, nil, `{"registration_domains":["d.io"]}`, func(c server.Config) any { return c.Registration.Domains }, []string{"d.io"}},
		{"org quota", "flag", []string{"--org-quota-bytes", "11"}, nil, "", func(c server.Config) any { return c.OrgQuotaBytes }, int64(11)},
		{"org quota", "env", nil, map[string]string{"ORG_QUOTA_BYTES": "12"}, "", func(c server.Config) any { return c.OrgQuotaBytes }, int64(12)},
		{"org quota", "file", nil, nil, `{"org_quota_bytes":13}`, func(c server.Config) any { return c.OrgQuotaBytes }, int64(13)},
		{"org quota default", "file", nil, nil, `{}`, func(c server.Config) any { return c.OrgQuotaBytes }, int64(defaultOrgQuotaBytes)},
		{"upload limit", "flag", []string{"--max-upload-bytes", "21"}, nil, "", func(c server.Config) any { return c.Limits.UploadBytes }, int64(21)},
		{"upload limit", "env", nil, map[string]string{"MAX_UPLOAD_BYTES": "22"}, "", func(c server.Config) any { return c.Limits.UploadBytes }, int64(22)},
		{"upload limit", "file", nil, nil, `{"max_upload_bytes":23}`, func(c server.Config) any { return c.Limits.UploadBytes }, int64(23)},
		{"unpacked limit", "flag", []string{"--max-unpacked-bytes", "31"}, nil, "", func(c server.Config) any { return c.Limits.UnpackedBytes }, int64(31)},
		{"unpacked limit", "env", nil, map[string]string{"MAX_UNPACKED_BYTES": "32"}, "", func(c server.Config) any { return c.Limits.UnpackedBytes }, int64(32)},
		{"unpacked limit", "file", nil, nil, `{"max_unpacked_bytes":33}`, func(c server.Config) any { return c.Limits.UnpackedBytes }, int64(33)},
		{"file count limit", "flag", []string{"--max-package-files", "41"}, nil, "", func(c server.Config) any { return c.Limits.Files }, 41},
		{"file count limit", "env", nil, map[string]string{"MAX_PACKAGE_FILES": "42"}, "", func(c server.Config) any { return c.Limits.Files }, 42},
		{"file count limit", "file", nil, nil, `{"max_package_files":43}`, func(c server.Config) any { return c.Limits.Files }, 43},
		{"smtp host", "env", nil, map[string]string{"SMTP_HOST": "h1"}, "", str(func(c server.Config) string { return c.Email.Host }), "h1"},
		{"smtp host", "file", nil, nil, `{"smtp":{"host":"h2"}}`, str(func(c server.Config) string { return c.Email.Host }), "h2"},
		{"smtp port", "env", nil, map[string]string{"SMTP_PORT": "465"}, "", func(c server.Config) any { return c.Email.Port }, 465},
		{"smtp port", "file", nil, nil, `{"smtp":{"port":587}}`, func(c server.Config) any { return c.Email.Port }, 587},
		{"smtp username", "env", nil, map[string]string{"SMTP_USERNAME": "u1"}, "", str(func(c server.Config) string { return c.Email.Username }), "u1"},
		{"smtp username", "file", nil, nil, `{"smtp":{"username":"u2"}}`, str(func(c server.Config) string { return c.Email.Username }), "u2"},
		{"smtp password", "env", nil, map[string]string{"SMTP_PASSWORD": "p1"}, "", str(func(c server.Config) string { return c.Email.Password }), "p1"},
		{"smtp password", "file", nil, nil, `{"smtp":{"password":"p2"}}`, str(func(c server.Config) string { return c.Email.Password }), "p2"},
		{"smtp from", "env", nil, map[string]string{"SMTP_FROM": "a@x"}, "", str(func(c server.Config) string { return c.Email.From }), "a@x"},
		{"smtp from", "file", nil, nil, `{"smtp":{"from":"b@x"}}`, str(func(c server.Config) string { return c.Email.From }), "b@x"},
	}
	rates := []struct {
		env, key string
		get      func(server.Config) int
	}{
		{"RATE_LOGIN_PER_IP", "login_per_ip_per_minute", func(c server.Config) int { return c.RateLimits.LoginPerIP }},
		{"RATE_LOGIN_FAILURES", "login_failures_per_account", func(c server.Config) int { return c.RateLimits.LoginFailures }},
		{"RATE_REGISTER_PER_IP", "register_per_ip_per_hour", func(c server.Config) int { return c.RateLimits.RegisterPerIP }},
		{"RATE_2FA_FAILURES", "two_factor_failures_per_account", func(c server.Config) int { return c.RateLimits.TwoFactorFailures }},
		{"RATE_TOKENS_PER_ACCOUNT", "tokens_per_account_per_hour", func(c server.Config) int { return c.RateLimits.TokensPerAccount }},
		{"RATE_PUBLISH_PER_TOKEN", "publish_per_token_per_hour", func(c server.Config) int { return c.RateLimits.PublishPerToken }},
	}
	for _, r := range rates {
		get := r.get
		pick := func(c server.Config) any { return get(c) }
		c = append(c,
			settingCase{"rate " + r.env, "env", nil, map[string]string{r.env: "7"}, "", pick, 7},
			settingCase{"rate " + r.env, "file", nil, nil, `{"rate_limits":{"` + r.key + `":8}}`, pick, 8},
		)
	}
	return c
}

// runCase puts the case's environment and config file in place and returns the
// arguments that point at the file.
func runCase(t *testing.T, c settingCase) []string {
	t.Helper()
	for _, k := range allEnv {
		t.Setenv(k, "")
	}
	for k, v := range c.env {
		t.Setenv(k, v)
	}
	t.Chdir(t.TempDir())
	args := append([]string{}, c.args...)
	if c.file != "" {
		path := filepath.Join(t.TempDir(), "registry.config.json")
		if err := os.WriteFile(path, []byte(c.file), 0o600); err != nil {
			t.Fatal(err)
		}
		args = append(args, "--config", path)
	}
	return args
}

// Every setting given by flag, environment variable or config file reaches
// the server.Config that serve starts the server with.
func TestServeConfigReceivesEverySetting(t *testing.T) {
	for _, c := range settingCases() {
		t.Run(c.name+" by "+c.via, func(t *testing.T) {
			args := runCase(t, c)
			// serve refuses to start without these two, so give them via the
			// least specific route unless the case sets them.
			if c.name != "dsn" {
				t.Setenv("VELD_DSN", firstNonEmpty(c.env["VELD_DSN"], "postgres://x"))
			}
			if c.name != "secret" {
				t.Setenv("VELD_SECRET", firstNonEmpty(c.env["VELD_SECRET"], "0123456789abcdef"))
			}
			cfg, err := serveConfig(args, io.Discard)
			if err != nil {
				t.Fatal(err)
			}
			if got := c.got(cfg); !reflect.DeepEqual(got, c.want) {
				t.Fatalf("got %#v, want %#v", got, c.want)
			}
		})
	}
}

func firstNonEmpty(a, b string) string { return first(a, b) }

// A flag beats the environment, which beats the file, for the settings that
// have all three routes.
func TestServeConfigPrecedence(t *testing.T) {
	c := settingCase{env: map[string]string{"VELD_ADDR": ":env", "REGISTRATION_MODE": "domain", "MAX_UPLOAD_BYTES": "2"},
		file: `{"addr":":file","registration":"closed","max_upload_bytes":3,"dsn":"d","secret":"0123456789abcdef"}`}
	args := runCase(t, c)
	cfg, err := serveConfig(append(args, "--addr", ":flag"), io.Discard)
	if err != nil {
		t.Fatal(err)
	}
	if cfg.Addr != ":flag" || cfg.Registration.Mode != "domain" || cfg.Limits.UploadBytes != 2 {
		t.Fatalf("flag > env > file broken: %+v", cfg)
	}
}

// admin create-user and verify read the database, storage and secret by flag,
// environment variable and config file too.
func TestOperatorCommandsResolveCoreSettings(t *testing.T) {
	cases := []struct {
		via  string
		args []string
		env  map[string]string
		file string
	}{
		{"flag", []string{"--dsn", "dd", "--storage", "ss", "--secret", "kk"}, nil, ""},
		{"env", nil, map[string]string{"VELD_DSN": "dd", "VELD_STORAGE": "ss", "VELD_SECRET": "kk"}, ""},
		{"file", nil, nil, `{"dsn":"dd","storage":"ss","secret":"kk"}`},
	}
	for _, tc := range cases {
		for _, cmd := range []string{"admin create-user", "verify"} {
			t.Run(cmd+" by "+tc.via, func(t *testing.T) {
				args := runCase(t, settingCase{args: tc.args, env: tc.env, file: tc.file})
				var s settings
				fs := newFlags(cmd, io.Discard)
				s.bindCore(fs)
				if err := parseFlags(fs, args); err != nil {
					t.Fatal(err)
				}
				cfg, err := s.resolveStore()
				if err != nil {
					t.Fatal(err)
				}
				if cfg.DSN != "dd" || cfg.StoragePath != "ss" || cfg.JWTSecret != "kk" {
					t.Fatalf("got dsn %q storage %q secret %q", cfg.DSN, cfg.StoragePath, cfg.JWTSecret)
				}
			})
		}
	}
}

// A malformed value of a setting is an error at start-up, not a silent default.
func TestServeConfigRejectsBadValues(t *testing.T) {
	for env, bad := range map[string]string{
		"MAX_UPLOAD_BYTES": "x", "ORG_QUOTA_BYTES": "x", "RATE_LOGIN_PER_IP": "0", "SMTP_PORT": "99999",
	} {
		t.Run(env, func(t *testing.T) {
			args := runCase(t, settingCase{env: map[string]string{env: bad, "VELD_DSN": "d", "VELD_SECRET": "0123456789abcdef"}})
			if _, err := serveConfig(args, io.Discard); err == nil {
				t.Fatalf("%s=%q accepted", env, bad)
			}
		})
	}
}

// The Compose stack passes every environment variable the registry reads
// (VELD_ADDR is set by the image), and no longer claims the registration mode
// is not enforced.
func TestComposePassesEveryRegistrySetting(t *testing.T) {
	raw, err := os.ReadFile(filepath.Join("..", "..", "..", "deploy", "docker-compose.yml"))
	if err != nil {
		t.Fatal(err)
	}
	compose := string(raw)
	for _, name := range allEnv {
		if name == "VELD_ADDR" {
			continue
		}
		if !strings.Contains(compose, "      "+name+": ") {
			t.Errorf("deploy/docker-compose.yml does not pass %s to the registry", name)
		}
	}
	if !strings.Contains(compose, "TRUSTED_PROXIES: ${TRUSTED_PROXIES:-172.30.10.10/32}") {
		t.Error("Compose does not mark the Caddy container as the trusted proxy")
	}
	if strings.Contains(strings.ToLower(compose), "not enforced") {
		t.Error("Compose still says a setting is not enforced")
	}
}

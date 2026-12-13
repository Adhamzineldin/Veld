package main

import (
	"encoding/json"
	"flag"
	"fmt"
	"os"
	"strconv"
	"strings"

	"github.com/Adhamzineldin/Veld/registry/internal/server"
	"github.com/Adhamzineldin/Veld/registry/internal/server/email"
	"github.com/Adhamzineldin/Veld/registry/internal/server/handlers"
	"github.com/Adhamzineldin/Veld/registry/internal/server/ratelimit"
)

// fileConfig is the registry.config.json schema.
type fileConfig struct {
	Addr        string `json:"addr"`
	DSN         string `json:"dsn"`
	StoragePath string `json:"storage"`
	JWTSecret   string `json:"secret"`
	// TOTPKey encrypts two-factor secrets at rest: 32 bytes as base64 or hex.
	TOTPKey        string           `json:"totp_key"`
	BaseURL        string           `json:"base_url"`
	TrustedProxies []string         `json:"trusted_proxies"`
	CORSOrigins    []string         `json:"cors_allowed_origins"`
	RateLimits     ratelimit.Limits `json:"rate_limits"`
	// Package limits; absent means the default (see handlers.DefaultLimits).
	MaxUploadBytes   *int64 `json:"max_upload_bytes"`
	MaxUnpackedBytes *int64 `json:"max_unpacked_bytes"`
	MaxPackageFiles  *int64 `json:"max_package_files"`
	OrgQuotaBytes    *int64 `json:"org_quota_bytes"`
	// Registration mode (open, domain or closed) and, for domain, its domains.
	Registration        string   `json:"registration"`
	RegistrationDomains []string `json:"registration_domains"`
	// VersionCheckEnforce refuses a service publish whose breaking change has no
	// major version bump. Off by default: such a publish is only reported.
	VersionCheckEnforce bool `json:"version_check_enforce"`
	SMTP                struct {
		Host     string `json:"host"`
		Port     int    `json:"port"`
		Username string `json:"username"`
		Password string `json:"password"`
		From     string `json:"from"`
	} `json:"smtp"`
}

// loadFile reads the config file at path. An empty path means no file, which
// is fine. A file that cannot be read or parsed is an error naming the file:
// the registry never starts on settings it silently skipped.
func loadFile(path string) (fileConfig, error) {
	var c fileConfig
	if path == "" {
		return c, nil
	}
	data, err := os.ReadFile(path)
	if err != nil {
		return c, fmt.Errorf("cannot read the config file %s: %w", path, err)
	}
	if err := json.Unmarshal(data, &c); err != nil {
		return fileConfig{}, fmt.Errorf("cannot parse the config file %s: %w", path, err)
	}
	return c, nil
}

func first(candidates ...string) string {
	for _, c := range candidates {
		if c != "" {
			return c
		}
	}
	return ""
}

// settings are the flags of the registry commands. Each setting falls back to
// its environment variable, then to the config file, then to its default.
// bindCore is for every command that opens the database; bindServe adds the
// settings only the running server uses.
type settings struct {
	configFile, addr, dsn, storage, secret, cors, totpKey string
	limits                                                limitFlags
	registration                                          registrationFlags
	orgQuota                                              int64

	fs *flag.FlagSet // set by bind; resolve reads which flags were given
}

// bindCore registers the flags every command shares.
func (s *settings) bindCore(fs *flag.FlagSet) {
	s.fs = fs
	fs.StringVar(&s.configFile, "config", "", "path to registry.config.json (auto-detected if omitted)")
	fs.StringVar(&s.addr, "addr", "", "listen address (default :8080)")
	fs.StringVar(&s.dsn, "dsn", "", "PostgreSQL DSN")
	fs.StringVar(&s.storage, "storage", "", "tarball storage directory (default ./packages)")
	fs.StringVar(&s.secret, "secret", "", "JWT signing secret (min 16 chars)")
}

// bindServe registers the core flags and the server-only ones.
func (s *settings) bindServe(fs *flag.FlagSet) {
	s.bindCore(fs)
	fs.StringVar(&s.totpKey, "totp-key", "", "key (32 bytes, base64 or hex) that encrypts two-factor secrets in the database (default none: stored plain, with a warning)")
	fs.StringVar(&s.cors, "cors-allowed-origins", "", "comma-separated browser origins allowed to call the API cross-site (default none)")
	defineLimitFlags(fs, &s.limits)
	defineRegistrationFlags(fs, &s.registration)
	fs.Int64Var(&s.orgQuota, "org-quota-bytes", 0, "tarball bytes one organization may hold, 0 for no quota (default 1073741824)")
}

// flagsGiven returns the names of the flags given on the command line.
func (s *settings) flagsGiven() map[string]bool {
	set := map[string]bool{}
	if s.fs != nil {
		s.fs.Visit(func(f *flag.Flag) { set[f.Name] = true })
	}
	return set
}

// configPath returns the explicit config file (--config, then VELD_CONFIG), or
// the first default one that exists.
func (s *settings) configPath() string {
	if s.configFile != "" {
		return s.configFile
	}
	if env := os.Getenv("VELD_CONFIG"); env != "" {
		return env
	}
	for _, c := range []string{"registry.config.json", "veld/registry.config.json"} {
		if _, err := os.Stat(c); err == nil {
			return c
		}
	}
	return ""
}

// resolveCore merges flags, environment and the config file into the settings
// the operator commands need: address, database, storage, secret and base URL.
// It does not check that required values are present; each command does.
func (s *settings) resolveCore(fc fileConfig) server.Config {
	return server.Config{
		Addr:        first(s.addr, os.Getenv("VELD_ADDR"), fc.Addr, ":8080"),
		DSN:         first(s.dsn, os.Getenv("VELD_DSN"), fc.DSN),
		StoragePath: first(s.storage, os.Getenv("VELD_STORAGE"), fc.StoragePath, "./packages"),
		JWTSecret:   first(s.secret, os.Getenv("VELD_SECRET"), fc.JWTSecret),
		BaseURL:     first(os.Getenv("VELD_BASE_URL"), fc.BaseURL),
	}
}

// resolve merges flags, environment and the config file into the full server
// config. A setting that is not a valid value is an error, never a default.
func (s *settings) resolve() (server.Config, error) {
	fc, err := loadFile(s.configPath())
	if err != nil {
		return server.Config{}, err
	}
	cfg := s.resolveCore(fc)
	set := s.flagsGiven()
	port, err := smtpPort(fc.SMTP.Port)
	if err != nil {
		return server.Config{}, err
	}
	quota, err := pickInt64(set["org-quota-bytes"], s.orgQuota, "ORG_QUOTA_BYTES", fc.OrgQuotaBytes, defaultOrgQuotaBytes)
	if err != nil {
		return server.Config{}, err
	}
	limits, err := packageLimits(set, s.limits, fc)
	if err != nil {
		return server.Config{}, err
	}
	rates, err := envLimits(fc.RateLimits)
	if err != nil {
		return server.Config{}, err
	}
	mode, domains := registrationSettings(set, s.registration, fc)
	cfg.Limits = limits
	cfg.OrgQuotaBytes = quota
	cfg.Registration = handlers.Registration{Mode: mode, Domains: domains}
	cfg.TOTPKey = first(s.totpKey, os.Getenv("VELD_TOTP_KEY"), fc.TOTPKey)
	cfg.CORSAllowedOrigins = firstList(s.cors, os.Getenv("CORS_ALLOWED_ORIGINS"), fc.CORSOrigins)
	cfg.TrustedProxies = trustedProxies(fc.TrustedProxies)
	cfg.RateLimits = rates
	cfg.EnforceVersionCheck = boolSetting("VERSION_CHECK_ENFORCE", fc.VersionCheckEnforce)
	cfg.Email = email.Config{
		Host:     first(os.Getenv("SMTP_HOST"), fc.SMTP.Host),
		Port:     port,
		Username: first(os.Getenv("SMTP_USERNAME"), fc.SMTP.Username),
		Password: first(os.Getenv("SMTP_PASSWORD"), fc.SMTP.Password),
		From:     first(os.Getenv("SMTP_FROM"), fc.SMTP.From),
	}
	return cfg, nil
}

// smtpPort returns SMTP_PORT when it is set, else the config file value (0 means
// the mail package default). A value that is not a port number is an error, not ignored.
func smtpPort(fromFile int) (int, error) {
	v, ok := os.LookupEnv("SMTP_PORT")
	if !ok || v == "" {
		return fromFile, nil
	}
	n, err := strconv.Atoi(v)
	if err != nil || n < 1 || n > 65535 {
		return 0, fmt.Errorf("SMTP_PORT=%q is not a port number (1-65535)", v)
	}
	return n, nil
}

// pickInt64 resolves one whole-number setting in the usual order: the flag
// when it was given, then the environment variable env, then the config
// file, then def. A value that is not a number is an error, never a default.
func pickInt64(flagSet bool, flagVal int64, env string, file *int64, def int64) (int64, error) {
	if flagSet {
		return flagVal, nil
	}
	if v := os.Getenv(env); v != "" {
		n, err := strconv.ParseInt(v, 10, 64)
		if err != nil {
			return 0, fmt.Errorf("%s must be a whole number: %w", env, err)
		}
		return n, nil
	}
	if file != nil {
		return *file, nil
	}
	return def, nil
}

// limitFlags are the package-limit flags as parsed. Unset flags are zero.
type limitFlags struct {
	upload, unpacked, files int64
}

// packageLimits resolves the upload limits. Zero means "use the default",
// which the server applies (handlers.DefaultLimits).
func packageLimits(set map[string]bool, f limitFlags, fc fileConfig) (handlers.Limits, error) {
	upload, err := pickInt64(set["max-upload-bytes"], f.upload, "MAX_UPLOAD_BYTES", fc.MaxUploadBytes, 0)
	if err != nil {
		return handlers.Limits{}, err
	}
	unpacked, err := pickInt64(set["max-unpacked-bytes"], f.unpacked, "MAX_UNPACKED_BYTES", fc.MaxUnpackedBytes, 0)
	if err != nil {
		return handlers.Limits{}, err
	}
	files, err := pickInt64(set["max-package-files"], f.files, "MAX_PACKAGE_FILES", fc.MaxPackageFiles, 0)
	if err != nil {
		return handlers.Limits{}, err
	}
	return handlers.Limits{UploadBytes: upload, UnpackedBytes: unpacked, Files: int(files)}, nil
}

// defineLimitFlags registers the package-limit flags on fs.
func defineLimitFlags(fs *flag.FlagSet, f *limitFlags) {
	fs.Int64Var(&f.upload, "max-upload-bytes", 0, "largest package upload in bytes (default 5242880)")
	fs.Int64Var(&f.unpacked, "max-unpacked-bytes", 0, "largest unpacked package in bytes (default 20971520)")
	fs.Int64Var(&f.files, "max-package-files", 0, "most files in one package (default 1000)")
}

// registrationFlags are the registration flags as parsed. Unset flags are empty.
type registrationFlags struct {
	mode, domains string
}

// defineRegistrationFlags registers the registration flags on fs.
func defineRegistrationFlags(fs *flag.FlagSet, f *registrationFlags) {
	fs.StringVar(&f.mode, "registration", "", "who may create an account: open, domain or closed (default closed)")
	fs.StringVar(&f.domains, "registration-domains", "", "comma-separated email domains for registration mode domain")
}

// registrationSettings resolves the registration mode and domains: the flag,
// then REGISTRATION_MODE and REGISTRATION_DOMAINS, then the config file. An
// unset mode is closed; the server checks the combination when it starts.
func registrationSettings(set map[string]bool, f registrationFlags, fc fileConfig) (string, []string) {
	mode := f.mode
	if !set["registration"] {
		mode = first(os.Getenv("REGISTRATION_MODE"), fc.Registration)
	}
	if mode == "" {
		mode = "closed"
	}
	if set["registration-domains"] {
		return mode, splitList(f.domains)
	}
	if env := os.Getenv("REGISTRATION_DOMAINS"); env != "" {
		return mode, splitList(env)
	}
	return mode, fc.RegistrationDomains
}

// splitList splits a comma-separated list, dropping blanks.
func splitList(s string) []string {
	var out []string
	for _, part := range strings.Split(s, ",") {
		if p := strings.TrimSpace(part); p != "" {
			out = append(out, p)
		}
	}
	return out
}

// defaultOrgQuotaBytes is the storage quota of one organization: 1 GB.
const defaultOrgQuotaBytes = 1 << 30

// trustedProxies is TRUSTED_PROXIES (comma-separated) when set, else the file's list.
func trustedProxies(fromFile []string) []string {
	v := os.Getenv("TRUSTED_PROXIES")
	if v == "" {
		return fromFile
	}
	return splitList(v)
}

// envLimits overrides the file's rate limits with the RATE_* variables. A
// value that is not a positive whole number is an error, never ignored, and so
// is a negative count in the file.
func envLimits(fromFile ratelimit.Limits) (ratelimit.Limits, error) {
	if err := fromFile.Validate(); err != nil {
		return fromFile, err
	}
	l := fromFile
	settings := []struct {
		env string
		dst *int
	}{
		{"RATE_LOGIN_PER_IP", &l.LoginPerIP},
		{"RATE_LOGIN_FAILURES", &l.LoginFailures},
		{"RATE_REGISTER_PER_IP", &l.RegisterPerIP},
		{"RATE_2FA_FAILURES", &l.TwoFactorFailures},
		{"RATE_TOKENS_PER_ACCOUNT", &l.TokensPerAccount},
		{"RATE_PUBLISH_PER_TOKEN", &l.PublishPerToken},
		{"RATE_RESEND_VERIFICATION", &l.ResendVerification},
		{"RATE_INVITATIONS_PER_ACCOUNT", &l.Invitations},
	}
	for _, s := range settings {
		v := os.Getenv(s.env)
		if v == "" {
			continue
		}
		n, err := strconv.Atoi(v)
		if err != nil || n <= 0 {
			return l, fmt.Errorf("%s must be a positive whole number, got %q", s.env, v)
		}
		*s.dst = n
	}
	return l, nil
}

// firstList returns the list from the first source that sets it: the flag, the
// environment (comma-separated), then the config file.
func firstList(flagValue, envValue string, fromFile []string) []string {
	if flagValue != "" {
		return splitList(flagValue)
	}
	if envValue != "" {
		return splitList(envValue)
	}
	return fromFile
}

// boolSetting reads a boolean from the environment variable env when it is
// set to a valid value, and from the config file otherwise.
func boolSetting(env string, fromFile bool) bool {
	raw := os.Getenv(env)
	if raw == "" {
		return fromFile
	}
	v, err := strconv.ParseBool(raw)
	if err != nil {
		fmt.Fprintf(os.Stderr, "warning: %s=%q is not a boolean; using the config file value\n", env, raw)
		return fromFile
	}
	return v
}

// resolveStore resolves only what the operator commands (admin, verify) use:
// the database, storage, secret and addresses. Settings that only the running
// server reads are not looked at, so a bad value there cannot stop an operator.
func (s *settings) resolveStore() (server.Config, error) {
	fc, err := loadFile(s.configPath())
	if err != nil {
		return server.Config{}, err
	}
	return s.resolveCore(fc), nil
}

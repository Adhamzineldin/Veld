// Command veld-registry runs the Veld package registry server.
//
// Configuration precedence (highest first): flags, environment variables,
// registry.config.json, defaults.
package main

import (
	"context"
	"encoding/json"
	"flag"
	"fmt"
	"os"
	"os/signal"
	"strconv"
	"strings"
	"syscall"

	"github.com/Adhamzineldin/Veld/registry/internal/server"
	"github.com/Adhamzineldin/Veld/registry/internal/server/email"
	"github.com/Adhamzineldin/Veld/registry/internal/server/handlers"
	"github.com/Adhamzineldin/Veld/registry/internal/server/ratelimit"
)

type fileConfig struct {
	Addr           string           `json:"addr"`
	DSN            string           `json:"dsn"`
	StoragePath    string           `json:"storage"`
	JWTSecret      string           `json:"secret"`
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

func loadFile(path string) fileConfig {
	var c fileConfig
	data, err := os.ReadFile(path)
	if err != nil {
		return c
	}
	if err := json.Unmarshal(data, &c); err != nil {
		fmt.Fprintf(os.Stderr, "warning: could not parse %s: %v\n", path, err)
	}
	return c
}

func first(candidates ...string) string {
	for _, c := range candidates {
		if c != "" {
			return c
		}
	}
	return ""
}

func main() {
	if err := run(); err != nil {
		fmt.Fprintln(os.Stderr, "error:", err)
		os.Exit(1)
	}
}

func run() error {
	var configFile, flagAddr, flagDSN, flagStorage, flagSecret, flagCORS string
	flag.StringVar(&configFile, "config", "", "path to registry.config.json (auto-detected if omitted)")
	flag.StringVar(&flagAddr, "addr", "", "listen address (default :8080)")
	flag.StringVar(&flagDSN, "dsn", "", "PostgreSQL DSN")
	flag.StringVar(&flagStorage, "storage", "", "tarball storage directory (default ./packages)")
	flag.StringVar(&flagSecret, "secret", "", "JWT signing secret (min 16 chars)")
	flag.StringVar(&flagCORS, "cors-allowed-origins", "", "comma-separated browser origins allowed to call the API cross-site (default none)")
	limitFlags := defineLimitFlags()
	regFlags := defineRegistrationFlags()
	quotaFlag := flag.Int64("org-quota-bytes", 0, "tarball bytes one organization may hold, 0 for no quota (default 1073741824)")
	flag.Parse()

	cfgPath := configFile
	if cfgPath == "" {
		for _, c := range []string{"registry.config.json", "veld/registry.config.json"} {
			if _, err := os.Stat(c); err == nil {
				cfgPath = c
				break
			}
		}
	}
	fc := loadFile(cfgPath)
	quota, err := pickInt64(flagsSet()["org-quota-bytes"], *quotaFlag, "ORG_QUOTA_BYTES", fc.OrgQuotaBytes, defaultOrgQuotaBytes)
	if err != nil {
		return err
	}
	regMode, regDomains := registrationSettings(flagsSet(), *regFlags, fc)
	limits, err := packageLimits(flagsSet(), *limitFlags, fc)
	if err != nil {
		return err
	}

	rateLimits, err := envLimits(fc.RateLimits)
	if err != nil {
		return err
	}

	cfg := server.Config{
		Limits:              limits,
		OrgQuotaBytes:       quota,
		Registration:        handlers.Registration{Mode: regMode, Domains: regDomains},
		Addr:                first(flagAddr, os.Getenv("VELD_ADDR"), fc.Addr, ":8080"),
		DSN:                 first(flagDSN, os.Getenv("VELD_DSN"), fc.DSN),
		StoragePath:         first(flagStorage, os.Getenv("VELD_STORAGE"), fc.StoragePath, "./packages"),
		JWTSecret:           first(flagSecret, os.Getenv("VELD_SECRET"), fc.JWTSecret),
		BaseURL:             first(os.Getenv("VELD_BASE_URL"), fc.BaseURL),
		CORSAllowedOrigins:  firstList(flagCORS, os.Getenv("CORS_ALLOWED_ORIGINS"), fc.CORSOrigins),
		TrustedProxies:      trustedProxies(fc.TrustedProxies),
		RateLimits:          rateLimits,
		EnforceVersionCheck: boolSetting("VERSION_CHECK_ENFORCE", fc.VersionCheckEnforce),
		Email: email.Config{
			Host:     first(os.Getenv("SMTP_HOST"), fc.SMTP.Host),
			Port:     fc.SMTP.Port,
			Username: first(os.Getenv("SMTP_USERNAME"), fc.SMTP.Username),
			Password: first(os.Getenv("SMTP_PASSWORD"), fc.SMTP.Password),
			From:     first(os.Getenv("SMTP_FROM"), fc.SMTP.From),
		},
	}
	if cfg.DSN == "" {
		return fmt.Errorf("database DSN is required (--dsn, VELD_DSN or \"dsn\" in registry.config.json)")
	}
	if cfg.JWTSecret == "" {
		return fmt.Errorf("JWT secret is required (--secret, VELD_SECRET or \"secret\" in registry.config.json; generate with: openssl rand -hex 32)")
	}

	srv, err := server.New(cfg)
	if err != nil {
		return fmt.Errorf("init: %w", err)
	}
	defer srv.Close()

	// SIGTERM is what docker stop, systemd and Kubernetes send.
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	fmt.Printf("Veld Registry listening on %s (storage: %s)\n", cfg.Addr, cfg.StoragePath)
	return srv.Start(ctx)
}

// trustedProxies is TRUSTED_PROXIES (comma-separated) when set, else the file's list.
func trustedProxies(fromFile []string) []string {
	v := os.Getenv("TRUSTED_PROXIES")
	if v == "" {
		return fromFile
	}
	var out []string
	for _, p := range strings.Split(v, ",") {
		if p = strings.TrimSpace(p); p != "" {
			out = append(out, p)
		}
	}
	return out
}

// envLimits overrides the file's rate limits with the RATE_* variables. A
// value that is not a positive whole number is an error, never ignored.
func envLimits(fromFile ratelimit.Limits) (ratelimit.Limits, error) {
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

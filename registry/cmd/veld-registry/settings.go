package main

import (
	"encoding/json"
	"flag"
	"fmt"
	"os"

	"github.com/Adhamzineldin/Veld/registry/internal/server"
	"github.com/Adhamzineldin/Veld/registry/internal/server/email"
)

// fileConfig is the registry.config.json schema.
type fileConfig struct {
	Addr        string `json:"addr"`
	DSN         string `json:"dsn"`
	StoragePath string `json:"storage"`
	JWTSecret   string `json:"secret"`
	BaseURL     string `json:"base_url"`
	SMTP        struct {
		Host     string `json:"host"`
		Port     int    `json:"port"`
		Username string `json:"username"`
		Password string `json:"password"`
		From     string `json:"from"`
	} `json:"smtp"`
}

func loadFile(path string) fileConfig {
	var c fileConfig
	if path == "" {
		return c
	}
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

// settings are the flags every subcommand shares. Each one falls back to the
// environment, then to the config file, then to its default.
type settings struct {
	configFile, addr, dsn, storage, secret string
}

func (s *settings) bind(fs *flag.FlagSet) {
	fs.StringVar(&s.configFile, "config", "", "path to registry.config.json (auto-detected if omitted)")
	fs.StringVar(&s.addr, "addr", "", "listen address (default :8080)")
	fs.StringVar(&s.dsn, "dsn", "", "PostgreSQL DSN")
	fs.StringVar(&s.storage, "storage", "", "tarball storage directory (default ./packages)")
	fs.StringVar(&s.secret, "secret", "", "JWT signing secret (min 16 chars)")
}

// configPath returns the explicit config file, or the first default one that exists.
func (s *settings) configPath() string {
	if s.configFile != "" {
		return s.configFile
	}
	for _, c := range []string{"registry.config.json", "veld/registry.config.json"} {
		if _, err := os.Stat(c); err == nil {
			return c
		}
	}
	return ""
}

// resolve merges flags, environment and the config file into a server config.
// It does not check that required values are present; each command does.
func (s *settings) resolve() server.Config {
	fc := loadFile(s.configPath())
	return server.Config{
		Addr:        first(s.addr, os.Getenv("VELD_ADDR"), fc.Addr, ":8080"),
		DSN:         first(s.dsn, os.Getenv("VELD_DSN"), fc.DSN),
		StoragePath: first(s.storage, os.Getenv("VELD_STORAGE"), fc.StoragePath, "./packages"),
		JWTSecret:   first(s.secret, os.Getenv("VELD_SECRET"), fc.JWTSecret),
		BaseURL:     first(os.Getenv("VELD_BASE_URL"), fc.BaseURL),
		Email: email.Config{
			Host:     first(os.Getenv("SMTP_HOST"), fc.SMTP.Host),
			Port:     fc.SMTP.Port,
			Username: first(os.Getenv("SMTP_USERNAME"), fc.SMTP.Username),
			Password: first(os.Getenv("SMTP_PASSWORD"), fc.SMTP.Password),
			From:     first(os.Getenv("SMTP_FROM"), fc.SMTP.From),
		},
	}
}

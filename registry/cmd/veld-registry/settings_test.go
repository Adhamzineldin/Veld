package main

import (
	"fmt"
	"os"
	"path/filepath"
	"testing"
)

// writeConfig writes a registry.config.json with the given SMTP port and returns its path.
func writeConfig(t *testing.T, port int) string {
	t.Helper()
	path := filepath.Join(t.TempDir(), "registry.config.json")
	body := fmt.Sprintf(`{"smtp": {"host": "mail.example", "port": %d}}`, port)
	if err := os.WriteFile(path, []byte(body), 0o600); err != nil {
		t.Fatal(err)
	}
	return path
}

func TestSMTPPortFromEnvironment(t *testing.T) {
	t.Setenv("SMTP_PORT", "465")
	s := settings{configFile: writeConfig(t, 0)}
	cfg, err := s.resolve()
	if err != nil {
		t.Fatalf("resolve: %v", err)
	}
	if cfg.Email.Port != 465 {
		t.Fatalf("Email.Port = %d, want 465 from SMTP_PORT", cfg.Email.Port)
	}
}

func TestSMTPPortEnvironmentBeatsConfigFile(t *testing.T) {
	t.Setenv("SMTP_PORT", "25")
	s := settings{configFile: writeConfig(t, 587)}
	cfg, err := s.resolve()
	if err != nil {
		t.Fatalf("resolve: %v", err)
	}
	if cfg.Email.Port != 25 {
		t.Fatalf("Email.Port = %d, want 25", cfg.Email.Port)
	}
}

func TestSMTPPortFromConfigFileWhenEnvironmentEmpty(t *testing.T) {
	t.Setenv("SMTP_PORT", "")
	s := settings{configFile: writeConfig(t, 2525)}
	cfg, err := s.resolve()
	if err != nil {
		t.Fatalf("resolve: %v", err)
	}
	if cfg.Email.Port != 2525 {
		t.Fatalf("Email.Port = %d, want 2525", cfg.Email.Port)
	}
}

func TestSMTPPortRejectsBadValues(t *testing.T) {
	for _, bad := range []string{"abc", "0", "65536", "-1", "587 "} {
		t.Run(bad, func(t *testing.T) {
			t.Setenv("SMTP_PORT", bad)
			s := settings{configFile: writeConfig(t, 0)}
			if _, err := s.resolve(); err == nil {
				t.Fatalf("SMTP_PORT=%q accepted, want an error", bad)
			}
		})
	}
}

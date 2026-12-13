package main

import (
	"bytes"
	"io"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// commandsReadingSettings are the subcommands that resolve settings, each with
// the arguments that would otherwise get past argument checking.
var commandsReadingSettings = map[string][]string{
	"serve":           {"serve"},
	"admin":           {"admin", "create-user", "--email", "a@b.c", "--username", "abc"},
	"seed-demo":       {"admin", "seed-demo", "--yes-load-demo-data"},
	"verify":          {"verify"},
	"migrate-storage": {"migrate-storage"},
	"healthcheck":     {"healthcheck"},
}

func clearConfigEnv(t *testing.T) {
	t.Helper()
	for _, name := range allEnv {
		t.Setenv(name, "")
	}
}

// refused runs args and returns the exit status and what was printed to stderr.
func refused(args []string) (int, string) {
	var stderr bytes.Buffer
	err := run(args, strings.NewReader("password-1234\n"), io.Discard, &stderr)
	return exitStatus(err, &stderr), stderr.String()
}

func TestNamedConfigFileThatCannotBeReadStopsEverySubcommand(t *testing.T) {
	clearConfigEnv(t)
	missing := filepath.Join(t.TempDir(), "nope.json")
	for name, args := range commandsReadingSettings {
		t.Run(name+" --config", func(t *testing.T) {
			full := append(append([]string{}, args...), "--config", missing)
			if name == "admin" || name == "seed-demo" {
				full = append(append([]string{}, args[:2]...), append(args[2:], "--config", missing)...)
			}
			status, msg := refused(full)
			if status != 1 || !strings.Contains(msg, missing) || !strings.Contains(msg, "cannot read the config file") {
				t.Fatalf("status %d, stderr %q: want status 1 naming %s", status, msg, missing)
			}
		})
		t.Run(name+" VELD_CONFIG", func(t *testing.T) {
			t.Setenv("VELD_CONFIG", missing)
			status, msg := refused(args)
			if status != 1 || !strings.Contains(msg, missing) {
				t.Fatalf("status %d, stderr %q: want status 1 naming %s", status, msg, missing)
			}
		})
	}
}

func TestDefaultConfigFileThatCannotBeParsedStopsStart(t *testing.T) {
	clearConfigEnv(t)
	dir := t.TempDir()
	if err := os.WriteFile(filepath.Join(dir, "registry.config.json"), []byte(`{"dsn": `), 0o600); err != nil {
		t.Fatal(err)
	}
	t.Chdir(dir)
	for name, args := range commandsReadingSettings {
		t.Run(name, func(t *testing.T) {
			status, msg := refused(args)
			if status != 1 || !strings.Contains(msg, "registry.config.json") || !strings.Contains(msg, "cannot parse the config file") {
				t.Fatalf("status %d, stderr %q", status, msg)
			}
		})
	}
}

func TestNamedConfigFileThatCannotBeParsedStopsStart(t *testing.T) {
	clearConfigEnv(t)
	bad := filepath.Join(t.TempDir(), "bad.json")
	if err := os.WriteFile(bad, []byte("not json"), 0o600); err != nil {
		t.Fatal(err)
	}
	if _, err := serveConfig([]string{"--config", bad}, io.Discard); err == nil || !strings.Contains(err.Error(), bad) {
		t.Fatalf("error %v, want one naming %s", err, bad)
	}
}

// No config file at all is fine: settings come from flags and the environment.
func TestNoConfigFileIsFine(t *testing.T) {
	clearConfigEnv(t)
	t.Chdir(t.TempDir())
	cfg, err := serveConfig([]string{"--dsn", "d", "--secret", "0123456789abcdef"}, io.Discard)
	if err != nil || cfg.DSN != "d" {
		t.Fatalf("got %+v, %v", cfg, err)
	}
}

// A named file that is valid is read, whether named by flag or VELD_CONFIG.
func TestVeldConfigNamesTheFile(t *testing.T) {
	clearConfigEnv(t)
	path := filepath.Join(t.TempDir(), "c.json")
	if err := os.WriteFile(path, []byte(`{"dsn":"fromfile","secret":"0123456789abcdef"}`), 0o600); err != nil {
		t.Fatal(err)
	}
	t.Setenv("VELD_CONFIG", path)
	cfg, err := serveConfig(nil, io.Discard)
	if err != nil || cfg.DSN != "fromfile" {
		t.Fatalf("got %+v, %v", cfg, err)
	}
}

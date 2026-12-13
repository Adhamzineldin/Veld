package main

import (
	"bytes"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// noConfigFile keeps the developer's own registry.config.json out of these tests.
func noConfigFile(t *testing.T) {
	t.Helper()
	t.Setenv("VELD_DSN", "")
	t.Setenv("VELD_SECRET", "")
	t.Setenv("VELD_STORAGE", "")
	t.Chdir(t.TempDir())
}

func TestNoArgumentsRoutesToServe(t *testing.T) {
	noConfigFile(t)
	var out, errOut bytes.Buffer
	err := run(nil, nil, &out, &errOut)
	if err == nil || !strings.Contains(err.Error(), "database DSN is required") {
		t.Fatalf("no args: got %v, want the serve DSN check", err)
	}
}

func TestFlagArgumentsRouteToServe(t *testing.T) {
	noConfigFile(t)
	var out, errOut bytes.Buffer
	err := run([]string{"--addr", ":0"}, nil, &out, &errOut)
	if err == nil || !strings.Contains(err.Error(), "database DSN is required") {
		t.Fatalf("flag args: got %v, want the serve DSN check", err)
	}
}

func TestVerifyReportsProblemsAsAnError(t *testing.T) {
	e := servertest.New(t)
	s := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(s, "acme")
	e.PublishOK(s, "acme", "demo", "1.0.0")
	if err := removeTarball(e.StorageDir()); err != nil {
		t.Fatal(err)
	}
	var out, errOut bytes.Buffer
	err := run([]string{"verify", "--dsn", e.DSN(), "--storage", e.StorageDir()}, nil, &out, &errOut)
	if err == nil || !strings.Contains(err.Error(), "1 tarball(s) missing or corrupt") {
		t.Fatalf("verify with a missing file: err=%v", err)
	}
	if !strings.Contains(out.String(), "PROBLEM missing:") {
		t.Errorf("problem not printed: %q", out.String())
	}
}

func TestCreateUserThroughRunReadsPasswordFromStdin(t *testing.T) {
	e := servertest.Database(t)
	var out, errOut bytes.Buffer
	stdin := strings.NewReader("correct horse battery\n")
	err := run([]string{"admin", "create-user", "--dsn", e.DSN(), "--email", "ops@example.com", "--username", "ops"}, stdin, &out, &errOut)
	if err != nil {
		t.Fatalf("create-user: %v", err)
	}
	if !strings.Contains(out.String(), "created user ops") {
		t.Fatalf("no confirmation printed: %q", out.String())
	}
}

// removeTarball deletes the one stored package file under dir.
func removeTarball(dir string) error {
	var target string
	err := filepath.Walk(dir, func(p string, info os.FileInfo, err error) error {
		if err == nil && !info.IsDir() && target == "" {
			target = p
		}
		return err
	})
	if err != nil {
		return err
	}
	return os.Remove(target)
}

// verify and admin create-user take the database (and storage) from the
// environment and from the config file too, not only from flags.
func TestOperatorCommandsReadEnvironmentAndConfigFile(t *testing.T) {
	e := servertest.New(t)
	s := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(s, "acme")
	e.PublishOK(s, "acme", "demo", "1.0.0")
	cfgFile := filepath.Join(t.TempDir(), "registry.config.json")
	body := `{"dsn": "` + e.DSN() + `", "storage": ` + strconv.Quote(filepath.ToSlash(e.StorageDir())) + `}`
	if err := os.WriteFile(cfgFile, []byte(body), 0o600); err != nil {
		t.Fatal(err)
	}
	routes := map[string]func(t *testing.T) []string{
		"env": func(t *testing.T) []string {
			noConfigFile(t)
			t.Setenv("VELD_DSN", e.DSN())
			t.Setenv("VELD_STORAGE", e.StorageDir())
			return nil
		},
		"file": func(t *testing.T) []string {
			noConfigFile(t)
			return []string{"--config", cfgFile}
		},
	}
	for name, setup := range routes {
		t.Run("verify by "+name, func(t *testing.T) {
			args := append([]string{"verify"}, setup(t)...)
			var out, errOut bytes.Buffer
			if err := run(args, nil, &out, &errOut); err != nil {
				t.Fatalf("verify: %v (%s)", err, errOut.String())
			}
			if !strings.Contains(out.String(), "checked 1 tarball(s): 0 problem(s)") {
				t.Fatalf("verify output %q", out.String())
			}
		})
		t.Run("create-user by "+name, func(t *testing.T) {
			args := append([]string{"admin", "create-user", "--email", name + "@example.com", "--username", "u" + name}, setup(t)...)
			var out, errOut bytes.Buffer
			if err := run(args, strings.NewReader("correct horse battery\n"), &out, &errOut); err != nil {
				t.Fatalf("create-user: %v (%s)", err, errOut.String())
			}
			e.Login(name+"@example.com", "correct horse battery")
		})
	}
}

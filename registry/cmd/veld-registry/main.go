// Command veld-registry runs the Veld package registry server and its
// operator commands.
//
//	veld-registry [serve] [flags]          run the server (the default)
//	veld-registry admin create-user ...    create an account from the shell
//	veld-registry healthcheck [--addr ...] probe /readyz (the container health check)
//	veld-registry verify ...               check stored tarballs against the database
//	veld-registry migrate-storage ...      move tarballs to content-addressed keys (--dry-run to preview)
//
// Configuration precedence (highest first): flags, environment variables,
// registry.config.json, defaults.
package main

import (
	"context"
	"errors"
	"flag"
	"fmt"
	"io"
	"os"
	"os/signal"
	"strings"
	"syscall"

	"github.com/Adhamzineldin/Veld/registry/internal/server"
)

func main() {
	err := run(os.Args[1:], os.Stdin, os.Stdout, os.Stderr)
	os.Exit(exitStatus(err, os.Stderr))
}

// usageError marks a command line the flag package rejected. The flag package has
// already printed the reason and the usage, so exitStatus does not print it again.
type usageError struct{ err error }

func (u usageError) Error() string { return u.err.Error() }
func (u usageError) Unwrap() error { return u.err }

// parseFlags parses args; a rejected command line becomes a usageError (exit 2).
func parseFlags(fs *flag.FlagSet, args []string) error {
	if err := fs.Parse(args); err != nil {
		if errors.Is(err, flag.ErrHelp) {
			return err
		}
		return usageError{err}
	}
	return nil
}

// exitStatus maps a command result to the process exit status: 0 for success and
// -h, 2 for a bad command line, 1 for any other error, which it prints to stderr.
func exitStatus(err error, stderr io.Writer) int {
	var usage usageError
	switch {
	case err == nil, errors.Is(err, flag.ErrHelp):
		return 0
	case errors.As(err, &usage):
		return 2
	default:
		fmt.Fprintln(stderr, "error:", err)
		return 1
	}
}

// run dispatches on the first argument. No argument, or a flag, means serve.
func run(args []string, stdin io.Reader, stdout, stderr io.Writer) error {
	if len(args) == 0 || strings.HasPrefix(args[0], "-") {
		return serve(args, stdout, stderr)
	}
	switch args[0] {
	case "serve":
		return serve(args[1:], stdout, stderr)
	case "migrate-storage":
		return runMigrateStorage(args[1:], stdout, stderr)
	case "verify":
		return runVerify(args[1:], stdout, stderr)
	case "healthcheck":
		return runHealthcheck(args[1:], stdout, stderr)
	case "admin":
		return runAdmin(args[1:], stdin, stdout, stderr)
	default:
		return fmt.Errorf("unknown command %q: use serve, admin create-user, healthcheck, verify or migrate-storage", args[0])
	}
}

func newFlags(name string, stderr io.Writer) *flag.FlagSet {
	fs := flag.NewFlagSet(name, flag.ContinueOnError)
	fs.SetOutput(stderr)
	return fs
}

// serveConfig parses the serve flags and resolves the full server config.
func serveConfig(args []string, stderr io.Writer) (server.Config, error) {
	var s settings
	fs := newFlags("veld-registry", stderr)
	s.bindServe(fs)
	if err := parseFlags(fs, args); err != nil {
		return server.Config{}, err
	}
	cfg, err := s.resolve()
	if err != nil {
		return server.Config{}, err
	}
	if cfg.DSN == "" {
		return server.Config{}, fmt.Errorf("database DSN is required (--dsn, VELD_DSN or \"dsn\" in registry.config.json)")
	}
	if cfg.JWTSecret == "" {
		return server.Config{}, fmt.Errorf("JWT secret is required (--secret, VELD_SECRET or \"secret\" in registry.config.json; generate with: openssl rand -hex 32)")
	}
	return cfg, nil
}

func serve(args []string, stdout, stderr io.Writer) error {
	cfg, err := serveConfig(args, stderr)
	if err != nil {
		return err
	}

	srv, err := server.New(cfg)
	if err != nil {
		return fmt.Errorf("init: %w", err)
	}
	defer srv.Close()

	// SIGTERM is what docker stop, systemd and Kubernetes send.
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	fmt.Fprintf(stdout, "Veld Registry listening on %s (storage: %s)\n", cfg.Addr, cfg.StoragePath)
	return srv.Start(ctx)
}

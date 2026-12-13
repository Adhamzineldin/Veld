// Command veld-registry runs the Veld package registry server and its
// operator commands.
//
//	veld-registry [serve] [flags]          run the server (the default)
//	veld-registry admin create-user ...    create an account from the shell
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
	if err == nil || errors.Is(err, flag.ErrHelp) {
		return
	}
	fmt.Fprintln(os.Stderr, "error:", err)
	os.Exit(1)
}

// run dispatches on the first argument. No argument, or a flag, means serve.
func run(args []string, stdin io.Reader, stdout, stderr io.Writer) error {
	if len(args) == 0 || strings.HasPrefix(args[0], "-") {
		return serve(args, stdout, stderr)
	}
	switch args[0] {
	case "serve":
		return serve(args[1:], stdout, stderr)
	case "verify":
		return runVerify(args[1:], stdout, stderr)
	case "admin":
		return runAdmin(args[1:], stdin, stdout, stderr)
	default:
		return fmt.Errorf("unknown command %q: use serve, admin create-user or verify", args[0])
	}
}

func newFlags(name string, stderr io.Writer) *flag.FlagSet {
	fs := flag.NewFlagSet(name, flag.ContinueOnError)
	fs.SetOutput(stderr)
	return fs
}

func serve(args []string, stdout, stderr io.Writer) error {
	var s settings
	fs := newFlags("veld-registry", stderr)
	s.bind(fs)
	if err := fs.Parse(args); err != nil {
		return err
	}
	cfg, err := s.resolve()
	if err != nil {
		return err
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
	fmt.Fprintf(stdout, "Veld Registry listening on %s (storage: %s)\n", cfg.Addr, cfg.StoragePath)
	return srv.Start(ctx)
}

package main

import (
	"errors"
	"fmt"
	"io"

	"github.com/Adhamzineldin/Veld/registry/internal/server"
)

// seedDemo loads the graduation-demo data. It does nothing unless the flag
// that names what it does is given, so it cannot run by accident, and it is a
// subcommand of its own: serve never calls it.
func seedDemo(args []string, stdout, stderr io.Writer) error {
	var s settings
	var yes bool
	fs := newFlags("veld-registry admin seed-demo", stderr)
	s.bindCore(fs)
	fs.BoolVar(&yes, "yes-load-demo-data", false, "required: confirm that demo accounts and packages may be added to this database")
	if err := parseFlags(fs, args); err != nil {
		return err
	}
	if !yes {
		return errors.New("seed-demo adds demo accounts (shared password) and packages to the database; " +
			"run it only on a throw-away registry, and pass --yes-load-demo-data to confirm")
	}
	cfg, err := s.resolveStore()
	if err != nil {
		return err
	}
	if cfg.DSN == "" {
		return errors.New("database DSN is required (--dsn, VELD_DSN or \"dsn\" in registry.config.json)")
	}
	if err := server.SeedDemo(cfg, stdout); err != nil {
		return err
	}
	fmt.Fprintf(stdout, "demo data loaded. Log in as demo-owner (owner@demo.invalid), demo-dev (dev@demo.invalid) or demo-partner (partner@demo.invalid) with password %s\n", server.DemoPassword)
	return nil
}

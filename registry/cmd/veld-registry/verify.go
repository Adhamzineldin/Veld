package main

import (
	"errors"
	"fmt"
	"io"

	"github.com/Adhamzineldin/Veld/registry/internal/server"
)

// runVerify checks every stored tarball against the database and reports each
// problem. It exits non-zero when any file is missing or corrupt, so a cron
// job or a restore drill can rely on the exit status.
func runVerify(args []string, stdout, stderr io.Writer) error {
	var s settings
	fs := newFlags("veld-registry verify", stderr)
	s.bindCore(fs)
	if err := parseFlags(fs, args); err != nil {
		return err
	}
	cfg, err := s.resolveStore()
	if err != nil {
		return err
	}
	if cfg.DSN == "" {
		return errors.New("database DSN is required (--dsn, VELD_DSN or \"dsn\" in registry.config.json)")
	}
	rep, err := server.VerifyStorage(cfg.DSN, cfg.StoragePath)
	if err != nil {
		return err
	}
	for _, p := range rep.Problems {
		fmt.Fprintln(stdout, "PROBLEM", p)
	}
	fmt.Fprintf(stdout, "checked %d tarball(s): %d problem(s)\n", rep.Checked, len(rep.Problems))
	if len(rep.Problems) > 0 {
		return fmt.Errorf("%d tarball(s) missing or corrupt", len(rep.Problems))
	}
	return nil
}

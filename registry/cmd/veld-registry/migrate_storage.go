package main

import (
	"context"
	"errors"
	"fmt"
	"io"

	"github.com/Adhamzineldin/Veld/registry/internal/server"
)

// runMigrateStorage moves tarballs stored under their old path keys to
// content-addressed blob keys. --dry-run reports what would move and changes
// nothing. It exits non-zero when any version could not be moved (a missing or
// mismatched file), so a script notices; those versions keep serving from
// their old key, and running the command again is always safe.
func runMigrateStorage(args []string, stdout, stderr io.Writer) error {
	var s settings
	var dryRun bool
	fs := newFlags("veld-registry migrate-storage", stderr)
	s.bindCore(fs)
	fs.BoolVar(&dryRun, "dry-run", false, "report what would move and change nothing")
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
	rep, err := server.MigrateStorage(context.Background(), cfg.DSN, cfg.StoragePath, dryRun)
	if err != nil {
		return err
	}
	if dryRun {
		fmt.Fprintf(stdout, "dry run: %d tarball(s) would move, %d would stay on their old key\n", rep.Migrated, rep.Failed)
	} else {
		fmt.Fprintf(stdout, "migrated %d tarball(s), %d left on their old key\n", rep.Migrated, rep.Failed)
	}
	if rep.Failed > 0 {
		return fmt.Errorf("%d tarball(s) are missing or do not match their sha256", rep.Failed)
	}
	return nil
}

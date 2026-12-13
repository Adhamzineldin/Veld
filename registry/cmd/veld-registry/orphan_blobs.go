package main

import (
	"errors"
	"fmt"
	"io"
	"time"

	"github.com/Adhamzineldin/Veld/registry/internal/server"
)

// defaultOrphanAge keeps a file that a publish is writing right now out of the
// list: only a file untouched for longer than this can be an orphan.
const defaultOrphanAge = time.Hour

// orphanBlobs lists the stored tarballs that no version row refers to (left
// behind by a crash between writing a file and recording its version) and,
// only with --delete, removes them. A listing changes nothing.
func orphanBlobs(args []string, stdout, stderr io.Writer) error {
	var s settings
	var del bool
	var minAge time.Duration
	fs := newFlags("veld-registry admin orphan-blobs", stderr)
	s.bindCore(fs)
	fs.BoolVar(&del, "delete", false, "delete the orphaned files (default: only list them)")
	fs.DurationVar(&minAge, "min-age", defaultOrphanAge, "ignore files written more recently than this")
	if err := parseFlags(fs, args); err != nil {
		return err
	}
	if minAge < 0 {
		return errors.New("--min-age must not be negative")
	}
	cfg, err := s.resolveStore()
	if err != nil {
		return err
	}
	if cfg.DSN == "" {
		return errors.New("database DSN is required (--dsn, VELD_DSN or \"dsn\" in registry.config.json)")
	}
	rep, err := server.OrphanBlobs(cfg.DSN, cfg.StoragePath, minAge, del)
	if err != nil {
		return err
	}
	for _, o := range rep.Orphans {
		fmt.Fprintf(stdout, "orphan %s (%d bytes)\n", o.Key, o.Size)
	}
	if !del {
		fmt.Fprintf(stdout, "%d orphaned file(s), %d bytes; nothing deleted (run again with --delete to remove them)\n", len(rep.Orphans), rep.Bytes)
		return nil
	}
	fmt.Fprintf(stdout, "deleted %d of %d orphaned file(s), %d bytes listed; %d kept because a publish claimed them meanwhile\n",
		rep.Deleted, len(rep.Orphans), rep.Bytes, rep.Kept)
	return nil
}

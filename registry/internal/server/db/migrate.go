package db

import (
	"context"
	"database/sql"
	"embed"
	"errors"
	"fmt"
	"io/fs"
	"path"
	"regexp"
	"sort"
	"strconv"
)

// migrationFiles holds the numbered schema files, applied in numeric order.
//
//go:embed migrations/*.sql
var migrationFiles embed.FS

// baselineVersion is the schema every database had before numbered migrations
// existed. A database that has the tables but no schema_migrations table is
// recorded as already at this version, without running it again.
const baselineVersion = 1

// advisoryLockKey serialises migrations between servers that start at once.
const advisoryLockKey = 7310421

const ledgerDDL = `
CREATE TABLE IF NOT EXISTS schema_migrations (
  version    INTEGER PRIMARY KEY,
  name       TEXT NOT NULL,
  applied_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
)`

var migrationFileName = regexp.MustCompile(`^([0-9]{4})_([a-z0-9_]+)\.sql$`)

// migration is one schema file. Gaps in the numbers are allowed.
type migration struct {
	version int
	name    string // the part after the number, recorded in schema_migrations
	file    string // the file name, used in errors
	body    string
}

// loadMigrations reads every NNNN_name.sql file in dir and sorts them by number.
func loadMigrations(fsys fs.FS, dir string) ([]migration, error) {
	entries, err := fs.ReadDir(fsys, dir)
	if err != nil {
		return nil, fmt.Errorf("read migrations: %w", err)
	}
	var migs []migration
	seen := map[int]string{}
	for _, e := range entries {
		if e.IsDir() {
			continue
		}
		m, err := parseMigration(fsys, dir, e.Name())
		if err != nil {
			return nil, err
		}
		if other, dup := seen[m.version]; dup {
			return nil, fmt.Errorf("migrations %s and %s share number %04d", other, m.file, m.version)
		}
		seen[m.version] = m.file
		migs = append(migs, m)
	}
	sort.Slice(migs, func(i, j int) bool { return migs[i].version < migs[j].version })
	if len(migs) == 0 || migs[0].version != baselineVersion {
		return nil, fmt.Errorf("migrations must start with %04d", baselineVersion)
	}
	return migs, nil
}

func parseMigration(fsys fs.FS, dir, file string) (migration, error) {
	match := migrationFileName.FindStringSubmatch(file)
	if match == nil {
		return migration{}, fmt.Errorf("migration %q: the name must be NNNN_name.sql", file)
	}
	version, err := strconv.Atoi(match[1])
	if err != nil {
		return migration{}, fmt.Errorf("migration %q: %w", file, err)
	}
	body, err := fs.ReadFile(fsys, path.Join(dir, file))
	if err != nil {
		return migration{}, fmt.Errorf("read migration %q: %w", file, err)
	}
	return migration{version: version, name: match[2], file: file, body: string(body)}, nil
}

// applyMigrations runs every migration that is not yet recorded, each in its
// own transaction. A failure stops start-up and leaves earlier ones applied.
// The advisory lock is held for the whole run, so two starting servers cannot
// race; the second one finds nothing left to do.
func applyMigrations(ctx context.Context, conn *sql.DB, migs []migration) (err error) {
	c, err := conn.Conn(ctx)
	if err != nil {
		return fmt.Errorf("migrations: connection: %w", err)
	}
	defer c.Close()
	if _, err := c.ExecContext(ctx, `SELECT pg_advisory_lock($1)`, advisoryLockKey); err != nil {
		return fmt.Errorf("migrations: lock: %w", err)
	}
	// Unlock before the connection goes back to the pool, or the lock is kept.
	defer func() {
		if _, uerr := c.ExecContext(ctx, `SELECT pg_advisory_unlock($1)`, advisoryLockKey); uerr != nil && err == nil {
			err = fmt.Errorf("migrations: unlock: %w", uerr)
		}
	}()
	if err := prepareLedger(ctx, c, migs); err != nil {
		return err
	}
	applied, err := appliedVersions(ctx, c)
	if err != nil {
		return err
	}
	for _, m := range migs {
		if applied[m.version] {
			continue
		}
		if err := applyOne(ctx, c, m); err != nil {
			return fmt.Errorf("migration %s: %w", m.file, err)
		}
	}
	return nil
}

// prepareLedger creates schema_migrations. When the tables exist but the ledger
// does not, the database was created by the pre-migration schema: the baseline
// is recorded as applied and its data is left alone.
func prepareLedger(ctx context.Context, c *sql.Conn, migs []migration) error {
	var ledger, users sql.NullString
	if err := c.QueryRowContext(ctx,
		`SELECT to_regclass('schema_migrations')::text, to_regclass('users')::text`,
	).Scan(&ledger, &users); err != nil {
		return fmt.Errorf("migrations: inspect: %w", err)
	}
	if ledger.Valid {
		return nil
	}
	return withTx(ctx, c, func(tx *sql.Tx) error {
		if _, err := tx.ExecContext(ctx, ledgerDDL); err != nil {
			return err
		}
		if !users.Valid {
			return nil
		}
		base := migs[0]
		_, err := tx.ExecContext(ctx,
			`INSERT INTO schema_migrations(version, name) VALUES($1, $2)`, base.version, base.name)
		return err
	})
}

func appliedVersions(ctx context.Context, c *sql.Conn) (map[int]bool, error) {
	rows, err := c.QueryContext(ctx, `SELECT version FROM schema_migrations`)
	if err != nil {
		return nil, fmt.Errorf("migrations: list applied: %w", err)
	}
	defer rows.Close()
	applied := map[int]bool{}
	for rows.Next() {
		var v int
		if err := rows.Scan(&v); err != nil {
			return nil, fmt.Errorf("migrations: list applied: %w", err)
		}
		applied[v] = true
	}
	return applied, rows.Err()
}

func applyOne(ctx context.Context, c *sql.Conn, m migration) error {
	return withTx(ctx, c, func(tx *sql.Tx) error {
		if _, err := tx.ExecContext(ctx, m.body); err != nil {
			return err
		}
		_, err := tx.ExecContext(ctx,
			`INSERT INTO schema_migrations(version, name) VALUES($1, $2)`, m.version, m.name)
		return err
	})
}

// withTx runs fn in a transaction and commits it, or rolls back on error.
func withTx(ctx context.Context, c *sql.Conn, fn func(*sql.Tx) error) error {
	tx, err := c.BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	if err := fn(tx); err != nil {
		_ = tx.Rollback()
		return err
	}
	return tx.Commit()
}

// checkMigrated is the read-only counterpart of applyMigrations: it changes
// nothing and fails when the ledger is missing or any shipped migration is not
// recorded in it.
func checkMigrated(ctx context.Context, conn *sql.DB, migs []migration) error {
	var ledger sql.NullString
	if err := conn.QueryRowContext(ctx, `SELECT to_regclass('schema_migrations')::text`).Scan(&ledger); err != nil {
		return fmt.Errorf("migrations: inspect: %w", err)
	}
	if !ledger.Valid {
		return errors.New("database has no schema: start the server once (serve) to create it")
	}
	c, err := conn.Conn(ctx)
	if err != nil {
		return err
	}
	defer c.Close()
	applied, err := appliedVersions(ctx, c)
	if err != nil {
		return err
	}
	for _, m := range migs {
		if !applied[m.version] {
			return fmt.Errorf("migration %s is not applied: start the server once (serve) before this command", m.file)
		}
	}
	return nil
}

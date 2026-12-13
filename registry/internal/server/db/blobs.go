package db

import (
	"database/sql"
	"errors"
	"fmt"

	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

// WithKeyLock runs fn in one transaction that holds a PostgreSQL advisory lock
// for key. Transactions with the same key run one after another, so the blob
// work for one storage key (write, reference count, delete) is serialised
// across every server that shares the database.
func (d *DB) WithKeyLock(key string, fn func(tx *sql.Tx) error) (err error) {
	tx, err := d.conn.Begin()
	if err != nil {
		return err
	}
	defer func() {
		if err != nil {
			_ = tx.Rollback()
		}
	}()
	if _, err = tx.Exec(`SELECT pg_advisory_xact_lock(hashtextextended($1, 0))`, key); err != nil {
		return err
	}
	if err = fn(tx); err != nil {
		return err
	}
	return tx.Commit()
}

// InsertPackageVersionTx records a new version inside tx.
func (d *DB) InsertPackageVersionTx(tx *sql.Tx, v *models.PackageVersion) error {
	return insertVersion(tx, v)
}

// TombstonePackageVersionTx marks a version deleted inside tx and writes the
// audit row in the same transaction, so the mark and its audit row stand or fall
// together. The row stays as a tombstone: UNIQUE (package_id, version) then
// refuses any later publish of the same number, so a lockfile's sha256 for it
// can never match different bytes. It returns the tarball key the row pointed
// at when the mark is written, read in the same statement, and false when no
// live version matched (already deleted, for example by a concurrent delete);
// nothing is audited then.
func (d *DB) TombstonePackageVersionTx(tx *sql.Tx, packageID, version string, ev AuditEntry) (string, bool, error) {
	var key string
	err := tx.QueryRow(
		`UPDATE package_versions SET deleted_at = NOW()
		 WHERE package_id=$1 AND version=$2 AND deleted_at IS NULL
		 RETURNING tarball_key`, packageID, version,
	).Scan(&key)
	if errors.Is(err, sql.ErrNoRows) {
		return "", false, nil
	}
	if err != nil {
		return "", false, err
	}
	ev.Action = ActionVersionDelete
	if err := recordAudit(tx, ev); err != nil {
		return "", false, err
	}
	return key, true, nil
}

// CountLiveVersionsWithKey counts the live (not deleted) versions whose tarball
// is stored under key. Tombstones are not counted: a deleted version never
// serves its file, so it does not keep the file alive.
func (d *DB) CountLiveVersionsWithKey(tx *sql.Tx, key string) (int, error) {
	var n int
	err := tx.QueryRow(
		`SELECT count(*) FROM package_versions WHERE tarball_key=$1 AND deleted_at IS NULL`, key,
	).Scan(&n)
	return n, err
}

// ListLegacyVersions returns the live versions whose tarball is not yet stored
// under a sha256-addressed blob key, in id order.
func (d *DB) ListLegacyVersions(blobPrefix string) ([]*models.PackageVersion, error) {
	rows, err := d.conn.Query(
		versionSelectCols+` WHERE deleted_at IS NULL AND tarball_key NOT LIKE $1 ORDER BY id`,
		blobPrefix+"%",
	)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []*models.PackageVersion
	for rows.Next() {
		pv, err := scanVersionRow(rows)
		if err != nil {
			return nil, err
		}
		out = append(out, pv)
	}
	return out, rows.Err()
}

// RepointVersionTx moves one version from one tarball key to another inside
// tx. It reports false when the row no longer has fromKey, so a repeated or
// concurrent migration leaves it alone.
func (d *DB) RepointVersionTx(tx *sql.Tx, id, fromKey, toKey string) (bool, error) {
	res, err := tx.Exec(
		`UPDATE package_versions SET tarball_key=$3 WHERE id=$1 AND tarball_key=$2 AND deleted_at IS NULL`, id, fromKey, toKey,
	)
	if err != nil {
		return false, fmt.Errorf("repoint version %s: %w", id, err)
	}
	n, err := res.RowsAffected()
	return n == 1, err
}

// VersionHasKey reports whether the version is live and still points at key. A
// migration asks it after a failure to tell an unpublished version from a
// broken one.
func (d *DB) VersionHasKey(id, key string) (bool, error) {
	var n int
	err := d.conn.QueryRow(
		`SELECT COUNT(*) FROM package_versions WHERE id=$1 AND tarball_key=$2 AND deleted_at IS NULL`, id, key,
	).Scan(&n)
	return n > 0, err
}

// ListTarballKeys returns every tarball key any version row holds: live,
// deleted or yanked. A file under none of these keys belongs to no version.
func (d *DB) ListTarballKeys() (map[string]bool, error) {
	rows, err := d.conn.Query(`SELECT DISTINCT tarball_key FROM package_versions`)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	keys := map[string]bool{}
	for rows.Next() {
		var k string
		if err := rows.Scan(&k); err != nil {
			return nil, err
		}
		keys[k] = true
	}
	return keys, rows.Err()
}

// CountVersionsWithKey counts the version rows, in any state, that hold key.
// It runs inside the locked transaction of the caller.
func (d *DB) CountVersionsWithKey(tx *sql.Tx, key string) (int, error) {
	var n int
	err := tx.QueryRow(`SELECT count(*) FROM package_versions WHERE tarball_key=$1`, key).Scan(&n)
	return n, err
}

package db

import (
	"database/sql"
	"fmt"

	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

// QuotaError says a version would take its organization past its storage
// quota. Used and Limit are in bytes; Needed is the size of the refused version.
type QuotaError struct {
	Used, Limit, Needed int64
}

func (e *QuotaError) Error() string {
	return fmt.Sprintf("organization storage quota exceeded: %d bytes used of a %d-byte limit; this package needs %d more",
		e.Used, e.Limit, e.Needed)
}

// execer is what both *sql.DB and *sql.Tx can run statements on.
type execer interface {
	Exec(query string, args ...any) (sql.Result, error)
}

// orgUsage sums the size of the organization's versions that are not deleted.
// A deleted version frees its space; its tombstone row keeps no bytes counted.
func orgUsage(q interface {
	QueryRow(query string, args ...any) *sql.Row
}, orgID string) (int64, error) {
	var used int64
	err := q.QueryRow(`
		SELECT COALESCE(SUM(v.tarball_size), 0)
		FROM package_versions v JOIN packages p ON v.package_id = p.id
		WHERE p.org_id = $1 AND v.deleted_at IS NULL`, orgID).Scan(&used)
	return used, err
}

// OrgStorageUsed returns the bytes of tarballs the organization holds.
func (d *DB) OrgStorageUsed(orgID string) (int64, error) {
	return orgUsage(d.conn, orgID)
}

// CreatePackageVersionWithinQuota inserts v unless that would take the
// organization past limit bytes; a limit of 0 means no quota. The organization
// row is locked for the check and the insert, so two publishes into the same
// organization cannot both pass the check.
func (d *DB) CreatePackageVersionWithinQuota(v *models.PackageVersion, orgID string, limit int64) (err error) {
	tx, err := d.conn.Begin()
	if err != nil {
		return err
	}
	defer func() {
		if err != nil {
			_ = tx.Rollback() // the error being returned is the one that matters
		}
	}()
	if _, err = tx.Exec(`SELECT 1 FROM orgs WHERE id = $1 FOR UPDATE`, orgID); err != nil {
		return err
	}
	if limit > 0 {
		var used int64
		if used, err = orgUsage(tx, orgID); err != nil {
			return err
		}
		if used+v.TarballSize > limit {
			return &QuotaError{Used: used, Limit: limit, Needed: v.TarballSize}
		}
	}
	if err = insertVersion(tx, v); err != nil {
		return err
	}
	return tx.Commit()
}

// insertVersion writes one package_versions row.
func insertVersion(e execer, v *models.PackageVersion) error {
	_, err := e.Exec(`
		INSERT INTO package_versions(id,package_id,version,tarball_key,tarball_sha,tarball_size,manifest,published_by,published_at)
		VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)`,
		v.ID, v.PackageID, v.Version, v.TarballKey, v.TarballSHA,
		v.TarballSize, v.Manifest, v.PublishedBy, v.PublishedAt,
	)
	return err
}

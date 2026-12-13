package db

import (
	"database/sql"
	"encoding/json"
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
// organization past limit bytes; a limit of 0 means no quota. The check, the
// insert and the publish audit row run in one transaction.
func (d *DB) CreatePackageVersionWithinQuota(v *models.PackageVersion, orgID string, limit int64, ev AuditEntry) error {
	return d.inTx(func(tx *sql.Tx) error {
		return d.CreatePackageVersionWithinQuotaTx(tx, v, orgID, limit, ev)
	})
}

// CreatePackageVersionWithinQuotaTx does the work of CreatePackageVersionWithinQuota
// inside tx, which the caller commits or rolls back. The organization row is
// locked for the check and the insert, so two publishes into the same
// organization cannot both pass the check. The quota sums the size of every
// live version, so two versions with identical bytes count twice.
func (d *DB) CreatePackageVersionWithinQuotaTx(tx *sql.Tx, v *models.PackageVersion, orgID string, limit int64, ev AuditEntry) error {
	return d.createVersionTx(tx, nil, v, orgID, limit, ev)
}

// CreatePackageAndVersionWithinQuotaTx is CreatePackageVersionWithinQuotaTx for a
// first publish: the package row is created in the same transaction, after the
// organization lock is held, so a publish that fails leaves no empty package and
// a concurrent first publish of the same name never sees one that is about to
// vanish. When the package already exists (another publish committed it first)
// that row is used, and p.ID and v.PackageID are set to it.
func (d *DB) CreatePackageAndVersionWithinQuotaTx(tx *sql.Tx, p *models.Package, v *models.PackageVersion, orgID string, limit int64, ev AuditEntry) error {
	return d.createVersionTx(tx, p, v, orgID, limit, ev)
}

func (d *DB) createVersionTx(tx *sql.Tx, p *models.Package, v *models.PackageVersion, orgID string, limit int64, ev AuditEntry) error {
	if _, err := tx.Exec(`SELECT 1 FROM orgs WHERE id = $1 FOR UPDATE`, orgID); err != nil {
		return err
	}
	if p != nil {
		if err := ensurePackage(tx, p); err != nil {
			return err
		}
		v.PackageID = p.ID
	}
	if limit > 0 {
		used, err := orgUsage(tx, orgID)
		if err != nil {
			return err
		}
		if used+v.TarballSize > limit {
			return &QuotaError{Used: used, Limit: limit, Needed: v.TarballSize}
		}
	}
	if err := insertVersion(tx, v); err != nil {
		return err
	}
	ev.Action = ActionPackagePublish
	return recordAudit(tx, ev)
}

// insertVersion writes one package_versions row with the version's service
// metadata and check result, and one package_dependencies row per dependency, all
// through e so a caller's transaction covers them together.
func insertVersion(e execer, v *models.PackageVersion) error {
	consumesJSON, err := json.Marshal(orEmptyList(v.Consumes))
	if err != nil {
		return err
	}
	signaturesJSON, err := json.Marshal(orEmptyMap(v.Signatures))
	if err != nil {
		return err
	}
	kind, checkStatus := v.Kind, v.CheckStatus
	if kind == "" {
		kind = models.KindUnknown
	}
	if checkStatus == "" {
		checkStatus = models.CheckNotChecked
	}
	if _, err := e.Exec(`
		INSERT INTO package_versions(id,package_id,version,tarball_key,tarball_sha,tarball_size,manifest,published_by,published_at,
			kind,consumes,check_status,check_breaking,check_previous,signatures)
		VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15)`,
		v.ID, v.PackageID, v.Version, v.TarballKey, v.TarballSHA,
		v.TarballSize, v.Manifest, v.PublishedBy, v.PublishedAt,
		kind, string(consumesJSON), checkStatus, v.CheckBreaking, v.CheckPrevious, string(signaturesJSON),
	); err != nil {
		return err
	}
	for dep, rng := range v.Dependencies {
		if _, err := e.Exec(
			`INSERT INTO package_dependencies(version_id, dependency, range) VALUES($1,$2,$3)`,
			v.ID, dep, rng,
		); err != nil {
			return err
		}
	}
	return nil
}

func orEmptyList(l []string) []string {
	if l == nil {
		return []string{}
	}
	return l
}

func orEmptyMap(m map[string]string) map[string]string {
	if m == nil {
		return map[string]string{}
	}
	return m
}

// ensurePackage inserts p unless a package of that name already exists in its
// organization, in which case p.ID becomes the existing row's id.
func ensurePackage(tx *sql.Tx, p *models.Package) error {
	res, err := tx.Exec(
		`INSERT INTO packages(id,org_id,name,description,visibility,created_by,created_at)
		 VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT (org_id, name) DO NOTHING`,
		p.ID, p.OrgID, p.Name, p.Description, p.Visibility, p.CreatedBy, p.CreatedAt)
	if err != nil {
		return err
	}
	if n, err := res.RowsAffected(); err != nil || n == 1 {
		return err
	}
	return tx.QueryRow(`SELECT id FROM packages WHERE org_id = $1 AND name = $2`, p.OrgID, p.Name).Scan(&p.ID)
}

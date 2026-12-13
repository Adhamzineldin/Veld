package db

import (
	"time"
)

// DeprecateVersions sets the deprecation message and sunset date of each named
// live version, in one transaction: either all of them change or none does.
// A nil sunset clears any sunset date.
func (d *DB) DeprecateVersions(packageID string, versions []string, message string, sunset *time.Time) error {
	tx, err := d.conn.Begin()
	if err != nil {
		return err
	}
	defer func() { _ = tx.Rollback() }()
	for _, v := range versions {
		if _, err := tx.Exec(
			`UPDATE package_versions SET deprecated=$1, sunset_at=$2
			 WHERE package_id=$3 AND version=$4 AND deleted_at IS NULL`,
			message, sunset, packageID, v,
		); err != nil {
			return err
		}
	}
	return tx.Commit()
}

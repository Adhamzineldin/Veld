package db

import (
	"database/sql"
	"time"
)

// DeprecateVersions sets the deprecation message and sunset date of each named
// live version, in one transaction: either all of them change or none does. A
// nil sunset clears any sunset date. Every version that changed gets its own
// audit row in that transaction, with the target ev.Target + "@" + version, so
// a range deprecation reads like the single-version one. ev.Detail is copied
// into each row, together with the message and the sunset.
func (d *DB) DeprecateVersions(packageID string, versions []string, message string, sunset *time.Time, ev AuditEntry) error {
	return d.inTx(func(tx *sql.Tx) error {
		for _, v := range versions {
			res, err := tx.Exec(
				`UPDATE package_versions SET deprecated=$1, sunset_at=$2
				 WHERE package_id=$3 AND version=$4 AND deleted_at IS NULL`,
				message, sunset, packageID, v,
			)
			if err != nil {
				return err
			}
			if n, err := res.RowsAffected(); err != nil || n == 0 {
				if err != nil {
					return err
				}
				continue
			}
			if err := recordAudit(tx, deprecationEntry(ev, v, message, sunset)); err != nil {
				return err
			}
		}
		return nil
	})
}

// deprecationEntry completes ev for one version of a range deprecation.
func deprecationEntry(ev AuditEntry, version, message string, sunset *time.Time) AuditEntry {
	detail := map[string]any{"message": message, "sunset": nil}
	for k, val := range ev.Detail {
		detail[k] = val
	}
	if sunset != nil {
		detail["sunset"] = sunset.UTC().Format(time.RFC3339)
	}
	ev.Action, ev.Target, ev.Detail = ActionVersionDeprecate, ev.Target+"@"+version, detail
	return ev
}

package db

import "database/sql"

// SetOrgDefaultVisibility changes the visibility new packages of the org take.
// Existing packages keep their own visibility. The change is audited in the
// same transaction; setting the value it already has records nothing.
func (d *DB) SetOrgDefaultVisibility(orgID, visibility string, ev AuditEntry) error {
	return d.inTx(func(tx *sql.Tx) error {
		var previous string
		err := tx.QueryRow(`SELECT default_visibility FROM orgs WHERE id=$1 FOR UPDATE`, orgID).Scan(&previous)
		if err != nil {
			return err
		}
		if previous == visibility {
			return nil
		}
		if _, err := tx.Exec(`UPDATE orgs SET default_visibility=$1 WHERE id=$2`, visibility, orgID); err != nil {
			return err
		}
		ev.OrgID, ev.Action = orgID, ActionOrgDefaultVis
		ev.Detail = map[string]any{"visibility": visibility, "previous": previous}
		return recordAudit(tx, ev)
	})
}

// SetPackageVisibility changes one package's visibility. The change is audited
// in the same transaction; setting the value it already has records nothing.
// ev carries the actor, the org, the target and the address.
func (d *DB) SetPackageVisibility(packageID, visibility string, ev AuditEntry) error {
	return d.inTx(func(tx *sql.Tx) error {
		var previous string
		err := tx.QueryRow(`SELECT visibility FROM packages WHERE id=$1 FOR UPDATE`, packageID).Scan(&previous)
		if err != nil {
			return err
		}
		if previous == visibility {
			return nil
		}
		if _, err := tx.Exec(`UPDATE packages SET visibility=$1 WHERE id=$2`, visibility, packageID); err != nil {
			return err
		}
		ev.Action = ActionPackageVisible
		ev.Detail = map[string]any{"visibility": visibility, "previous": previous}
		return recordAudit(tx, ev)
	})
}

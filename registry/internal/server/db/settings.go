package db

// SetOrgDefaultVisibility changes the visibility new packages of the org take.
// Existing packages keep their own visibility.
func (d *DB) SetOrgDefaultVisibility(orgID, visibility string) error {
	_, err := d.conn.Exec(`UPDATE orgs SET default_visibility=$1 WHERE id=$2`, visibility, orgID)
	return err
}

// SetPackageVisibility changes one package's visibility.
func (d *DB) SetPackageVisibility(packageID, visibility string) error {
	_, err := d.conn.Exec(`UPDATE packages SET visibility=$1 WHERE id=$2`, visibility, packageID)
	return err
}

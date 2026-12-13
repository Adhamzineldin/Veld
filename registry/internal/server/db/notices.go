package db

import "fmt"

// Contact is a person an e-mail goes to.
type Contact struct {
	UserID   string
	Username string
	Email    string
}

// OrgOwnerContacts returns the owners of an organization whose e-mail address
// is verified. An unverified address may belong to someone else, so it is
// never mailed.
func (d *DB) OrgOwnerContacts(orgID string) ([]Contact, error) {
	rows, err := d.conn.Query(`
		SELECT u.id, u.username, u.email
		FROM org_members m JOIN users u ON u.id = m.user_id
		WHERE m.org_id = $1 AND m.role = 'owner' AND u.email_verified
		ORDER BY u.username`, orgID)
	if err != nil {
		return nil, fmt.Errorf("list owners of org %s: %w", orgID, err)
	}
	defer rows.Close()
	var out []Contact
	for rows.Next() {
		var c Contact
		if err := rows.Scan(&c.UserID, &c.Username, &c.Email); err != nil {
			return nil, err
		}
		out = append(out, c)
	}
	return out, rows.Err()
}

// ClaimDeprecationNotice records that userID is to be told about this
// deprecation of version. It reports true for the first claim only, so a
// deprecation is mailed once per person however often it is sent again.
func (d *DB) ClaimDeprecationNotice(userID, packageID, version, message string) (bool, error) {
	res, err := d.conn.Exec(`
		INSERT INTO deprecation_notices(user_id, package_id, version, message)
		VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING`, userID, packageID, version, message)
	if err != nil {
		return false, err
	}
	n, err := res.RowsAffected()
	return n == 1, err
}

// ReleaseDeprecationNotice undoes a claim whose e-mail could not be sent, so a
// later attempt for the same deprecation may mail the person.
func (d *DB) ReleaseDeprecationNotice(userID, packageID, version, message string) error {
	_, err := d.conn.Exec(`
		DELETE FROM deprecation_notices
		WHERE user_id=$1 AND package_id=$2 AND version=$3 AND message=$4`, userID, packageID, version, message)
	return err
}

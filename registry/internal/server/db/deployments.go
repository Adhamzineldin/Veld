package db

import (
	"database/sql"
	"time"
)

// Deployment is the version of a package recorded for one environment.
type Deployment struct {
	Environment string    `json:"environment"`
	Version     string    `json:"version"`
	RecordedAt  time.Time `json:"recorded_at"`
}

// RecordDeployment sets the version that runs in environment, replacing any
// version recorded before for it.
func (d *DB) RecordDeployment(packageID, environment, versionID, userID string) error {
	_, err := d.conn.Exec(`
		INSERT INTO deployments(package_id, environment, version_id, recorded_by, recorded_at)
		VALUES($1,$2,$3,$4,NOW())
		ON CONFLICT (package_id, environment)
		DO UPDATE SET version_id = EXCLUDED.version_id, recorded_by = EXCLUDED.recorded_by, recorded_at = EXCLUDED.recorded_at`,
		packageID, environment, versionID, nullStr(userID))
	return err
}

// ListDeployments returns the recorded environments of a package, by name.
func (d *DB) ListDeployments(packageID string) ([]Deployment, error) {
	rows, err := d.conn.Query(`
		SELECT dep.environment, v.version, dep.recorded_at
		FROM deployments dep JOIN package_versions v ON v.id = dep.version_id
		WHERE dep.package_id = $1
		ORDER BY dep.environment`, packageID)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []Deployment
	for rows.Next() {
		var x Deployment
		var at sql.NullTime
		if err := rows.Scan(&x.Environment, &x.Version, &at); err != nil {
			return nil, err
		}
		x.RecordedAt = at.Time
		out = append(out, x)
	}
	return out, rows.Err()
}

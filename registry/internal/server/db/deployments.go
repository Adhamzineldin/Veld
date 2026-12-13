package db

import (
	"database/sql"
	"errors"
	"time"
)

// Deployment is the version of a package recorded for one environment.
type Deployment struct {
	Environment string    `json:"environment"`
	Version     string    `json:"version"`
	RecordedAt  time.Time `json:"recorded_at"`
}

// RecordDeployment sets the version that runs in environment, replacing any
// version recorded before for it, and audits the change in the same
// transaction. ev carries the actor, the org, the target and the address; the
// detail gets the environment, the version and the version it replaced.
func (d *DB) RecordDeployment(packageID, environment, versionID, userID string, ev AuditEntry) error {
	return d.inTx(func(tx *sql.Tx) error {
		var previous sql.NullString
		err := tx.QueryRow(`SELECT v.version FROM deployments dep JOIN package_versions v ON v.id = dep.version_id
			WHERE dep.package_id=$1 AND dep.environment=$2`, packageID, environment).Scan(&previous)
		if err != nil && !errors.Is(err, sql.ErrNoRows) {
			return err
		}
		var version string
		if err := tx.QueryRow(`SELECT version FROM package_versions WHERE id=$1`, versionID).Scan(&version); err != nil {
			return err
		}
		if _, err := tx.Exec(`
			INSERT INTO deployments(package_id, environment, version_id, recorded_by, recorded_at)
			VALUES($1,$2,$3,$4,NOW())
			ON CONFLICT (package_id, environment)
			DO UPDATE SET version_id = EXCLUDED.version_id, recorded_by = EXCLUDED.recorded_by, recorded_at = EXCLUDED.recorded_at`,
			packageID, environment, versionID, nullStr(userID)); err != nil {
			return err
		}
		ev.Action = ActionDeploymentRecord
		ev.Detail = map[string]any{"environment": environment, "version": version, "previous": previous.String}
		return recordAudit(tx, ev)
	})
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

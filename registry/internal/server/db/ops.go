package db

import (
	"context"
	"fmt"
	"net/url"
	"strings"
)

// Ping checks that the database answers. The readiness probe uses it with a
// short deadline supplied by the caller.
func (d *DB) Ping(ctx context.Context) error { return d.conn.PingContext(ctx) }

// StoredTarball is the database's record of one package file that must exist.
type StoredTarball struct {
	Label  string // "org/name@version", for reports
	Key    string // storage key
	SHA256 string // hex digest recorded at publish
	Size   int64
}

// ListLiveTarballs returns every version whose file is still kept. Deleted
// versions are tombstones: their files were removed on purpose.
func (d *DB) ListLiveTarballs() ([]StoredTarball, error) {
	rows, err := d.conn.Query(`
		SELECT o.name, p.name, v.version, v.tarball_key, v.tarball_sha, v.tarball_size
		FROM package_versions v
		JOIN packages p ON p.id = v.package_id
		JOIN orgs o ON o.id = p.org_id
		WHERE v.deleted_at IS NULL
		ORDER BY o.name, p.name, v.version`)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []StoredTarball
	for rows.Next() {
		var org, name, version string
		var t StoredTarball
		if err := rows.Scan(&org, &name, &version, &t.Key, &t.SHA256, &t.Size); err != nil {
			return nil, err
		}
		t.Label = org + "/" + name + "@" + version
		out = append(out, t)
	}
	return out, rows.Err()
}

// readOnlyOption makes PostgreSQL refuse every write on the session.
const readOnlyOption = "-c default_transaction_read_only=on"

// readOnlyDSN returns dsn with the session set to read-only, so every
// connection of the pool refuses writes. It handles the URL form
// (postgres://...) and the key=value form.
func readOnlyDSN(dsn string) (string, error) {
	if strings.HasPrefix(dsn, "postgres://") || strings.HasPrefix(dsn, "postgresql://") {
		u, err := url.Parse(dsn)
		if err != nil {
			return "", fmt.Errorf("parse dsn: %w", err)
		}
		q := u.Query()
		q.Set("options", strings.TrimSpace(q.Get("options")+" "+readOnlyOption))
		u.RawQuery = q.Encode()
		return u.String(), nil
	}
	return dsn + " options='" + readOnlyOption + "'", nil
}

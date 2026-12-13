package db

import "fmt"

// Dependent is one live version that depends on a package.
type Dependent struct {
	OrgID      string
	OrgName    string
	Name       string
	Visibility string
	Version    string
	Range      string
	Yanked     bool
}

// ListDependents returns every live version whose dependencies name dependency
// (@org/name), in package and version order. The caller applies visibility.
func (d *DB) ListDependents(dependency string) ([]Dependent, error) {
	rows, err := d.conn.Query(`
		SELECT o.id, o.name, p.name, p.visibility, v.version, dep.range, v.yanked_at IS NOT NULL
		FROM package_dependencies dep
		JOIN package_versions v ON v.id = dep.version_id
		JOIN packages p ON p.id = v.package_id
		JOIN orgs o ON o.id = p.org_id
		WHERE dep.dependency = $1 AND v.deleted_at IS NULL
		ORDER BY o.name, p.name, v.published_at`, dependency)
	if err != nil {
		return nil, fmt.Errorf("list dependents of %s: %w", dependency, err)
	}
	defer rows.Close()
	var out []Dependent
	for rows.Next() {
		var x Dependent
		if err := rows.Scan(&x.OrgID, &x.OrgName, &x.Name, &x.Visibility, &x.Version, &x.Range, &x.Yanked); err != nil {
			return nil, err
		}
		out = append(out, x)
	}
	return out, rows.Err()
}

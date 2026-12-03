// Package db provides the PostgreSQL database layer for the Veld Registry.
package db

import (
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"time"

	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
	"github.com/lib/pq"
)

// IsUniqueViolation reports whether err is PostgreSQL's unique_violation
// (23505): the row already exists. Handlers answer 409 instead of 500.
func IsUniqueViolation(err error) bool {
	var pqErr *pq.Error
	return errors.As(err, &pqErr) && pqErr.Code == "23505"
}

// DB wraps *sql.DB with all registry query methods.
type DB struct{ conn *sql.DB }

// Open connects to PostgreSQL at dsn and runs schema migrations.
// dsn example: "postgres://user:pass@localhost:5432/veld?sslmode=disable"
func Open(dsn string) (*DB, error) {
	conn, err := sql.Open("postgres", dsn)
	if err != nil {
		return nil, err
	}
	conn.SetMaxOpenConns(25)
	conn.SetMaxIdleConns(5)
	conn.SetConnMaxLifetime(5 * time.Minute)
	if err := conn.Ping(); err != nil {
		return nil, fmt.Errorf("cannot reach postgres: %w", err)
	}
	d := &DB{conn: conn}
	if err := d.migrate(); err != nil {
		return nil, fmt.Errorf("migrate: %w", err)
	}
	return d, nil
}

// Close shuts down the connection pool.
func (d *DB) Close() error { return d.conn.Close() }

// ── Schema ────────────────────────────────────────────────────────────────────

func (d *DB) migrate() error {
	_, err := d.conn.Exec(schema)
	return err
}

const schema = `
CREATE TABLE IF NOT EXISTS users (
  id                   TEXT PRIMARY KEY,
  email                TEXT UNIQUE NOT NULL,
  username             TEXT UNIQUE NOT NULL,
  password_hash        TEXT NOT NULL,
  email_verified       BOOLEAN NOT NULL DEFAULT false,
  totp_enabled         BOOLEAN NOT NULL DEFAULT false,
  totp_secret          TEXT NOT NULL DEFAULT '',
  pending_totp_secret  TEXT NOT NULL DEFAULT '',
  created_at           TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS orgs (
  id           TEXT PRIMARY KEY,
  name         TEXT UNIQUE NOT NULL,
  display_name TEXT NOT NULL DEFAULT '',
  description  TEXT NOT NULL DEFAULT '',
  created_at   TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS org_members (
  org_id  TEXT NOT NULL REFERENCES orgs(id)  ON DELETE CASCADE,
  user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  role    TEXT NOT NULL CHECK (role IN ('owner','admin','member')),
  PRIMARY KEY (org_id, user_id)
);

CREATE TABLE IF NOT EXISTS packages (
  id          TEXT PRIMARY KEY,
  org_id      TEXT NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
  name        TEXT NOT NULL,
  description TEXT NOT NULL DEFAULT '',
  visibility  TEXT NOT NULL DEFAULT 'public' CHECK (visibility IN ('public','private')),
  created_by  TEXT REFERENCES users(id),
  created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW(),
  UNIQUE (org_id, name)
);

CREATE TABLE IF NOT EXISTS package_versions (
  id           TEXT PRIMARY KEY,
  package_id   TEXT NOT NULL REFERENCES packages(id) ON DELETE CASCADE,
  version      TEXT NOT NULL,
  tarball_key  TEXT NOT NULL,
  tarball_sha  TEXT NOT NULL,
  tarball_size BIGINT NOT NULL DEFAULT 0,
  manifest     TEXT NOT NULL DEFAULT '{}',
  deprecated   TEXT,
  published_by TEXT REFERENCES users(id),
  published_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
  UNIQUE (package_id, version)
);

CREATE TABLE IF NOT EXISTS tokens (
  id          TEXT PRIMARY KEY,
  user_id     TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  org_id      TEXT REFERENCES orgs(id) ON DELETE SET NULL,
  name        TEXT NOT NULL,
  token_hash  TEXT UNIQUE NOT NULL,
  scopes      TEXT NOT NULL DEFAULT '["read"]',
  expires_at  TIMESTAMPTZ,
  last_used   TIMESTAMPTZ,
  created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_packages_org  ON packages(org_id);
CREATE INDEX IF NOT EXISTS idx_versions_pkg  ON package_versions(package_id);
CREATE INDEX IF NOT EXISTS idx_tokens_user   ON tokens(user_id);

CREATE TABLE IF NOT EXISTS email_verification_tokens (
  token      TEXT PRIMARY KEY,
  user_id    TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  expires_at TIMESTAMPTZ NOT NULL
);

-- Migrations for existing tables (safe to re-run)
ALTER TABLE users ADD COLUMN IF NOT EXISTS email_verified      BOOLEAN NOT NULL DEFAULT false;
ALTER TABLE users ADD COLUMN IF NOT EXISTS totp_enabled        BOOLEAN NOT NULL DEFAULT false;
ALTER TABLE users ADD COLUMN IF NOT EXISTS totp_secret         TEXT NOT NULL DEFAULT '';
ALTER TABLE users ADD COLUMN IF NOT EXISTS pending_totp_secret TEXT NOT NULL DEFAULT '';
ALTER TABLE tokens ADD COLUMN IF NOT EXISTS parent_token_id TEXT REFERENCES tokens(id) ON DELETE CASCADE;
CREATE INDEX IF NOT EXISTS tokens_parent_token_id ON tokens(parent_token_id);
ALTER TABLE package_versions ADD COLUMN IF NOT EXISTS deleted_at TIMESTAMPTZ;

-- Emails and usernames are unique regardless of case. The indexes are only
-- created when existing data has no case-duplicates, so an older database
-- with such accounts still starts (those accounts keep working).
DO $$ BEGIN
  IF NOT EXISTS (SELECT 1 FROM users GROUP BY lower(email) HAVING count(*) > 1) THEN
    CREATE UNIQUE INDEX IF NOT EXISTS users_email_lower ON users (lower(email));
  END IF;
  IF NOT EXISTS (SELECT 1 FROM users GROUP BY lower(username) HAVING count(*) > 1) THEN
    CREATE UNIQUE INDEX IF NOT EXISTS users_username_lower ON users (lower(username));
  END IF;
END $$;
`

// ── Users ─────────────────────────────────────────────────────────────────────

const userSelectCols = `SELECT id,email,username,password_hash,email_verified,totp_enabled,totp_secret,pending_totp_secret,created_at FROM users`

func (d *DB) CreateUser(u *models.User) error {
	_, err := d.conn.Exec(
		`INSERT INTO users(id,email,username,password_hash,created_at) VALUES($1,$2,$3,$4,$5)`,
		u.ID, u.Email, u.Username, u.PasswordHash, u.CreatedAt,
	)
	return err
}

// GetUserByEmail finds a user regardless of the case of the address. If an
// older database holds two addresses that differ only in case, the oldest
// account wins, so the answer is always the same.
func (d *DB) GetUserByEmail(email string) (*models.User, error) {
	return d.scanUser(d.conn.QueryRow(userSelectCols+` WHERE lower(email)=lower($1) ORDER BY created_at LIMIT 1`, email))
}

// GetUserByUsername finds a user regardless of case, like GetUserByEmail.
func (d *DB) GetUserByUsername(username string) (*models.User, error) {
	return d.scanUser(d.conn.QueryRow(userSelectCols+` WHERE lower(username)=lower($1) ORDER BY created_at LIMIT 1`, username))
}

func (d *DB) GetUserByID(id string) (*models.User, error) {
	return d.scanUser(d.conn.QueryRow(userSelectCols+` WHERE id=$1`, id))
}

func (d *DB) scanUser(row *sql.Row) (*models.User, error) {
	u := &models.User{}
	if err := row.Scan(&u.ID, &u.Email, &u.Username, &u.PasswordHash,
		&u.EmailVerified, &u.TOTPEnabled, &u.TOTPSecret, &u.PendingTOTPSecret, &u.CreatedAt); err != nil {
		if err == sql.ErrNoRows {
			return nil, nil
		}
		return nil, err
	}
	return u, nil
}

// SetEmailVerified marks a user's email as verified.
func (d *DB) SetEmailVerified(userID string) error {
	_, err := d.conn.Exec(`UPDATE users SET email_verified=true WHERE id=$1`, userID)
	return err
}

// SetPendingTOTPSecret stores a provisional TOTP secret pending user confirmation.
func (d *DB) SetPendingTOTPSecret(userID, secret string) error {
	_, err := d.conn.Exec(`UPDATE users SET pending_totp_secret=$1 WHERE id=$2`, secret, userID)
	return err
}

// ConfirmTOTP promotes pending_totp_secret → totp_secret and enables TOTP.
func (d *DB) ConfirmTOTP(userID string) error {
	_, err := d.conn.Exec(`
		UPDATE users SET totp_secret=pending_totp_secret, pending_totp_secret='', totp_enabled=true
		WHERE id=$1`, userID)
	return err
}

// DisableTOTP clears the TOTP secret and disables TOTP for a user.
func (d *DB) DisableTOTP(userID string) error {
	_, err := d.conn.Exec(
		`UPDATE users SET totp_enabled=false, totp_secret='', pending_totp_secret='' WHERE id=$1`, userID,
	)
	return err
}

// CreateEmailVerificationToken stores a one-time email verification token.
func (d *DB) CreateEmailVerificationToken(token, userID string, expiresAt time.Time) error {
	_, err := d.conn.Exec(
		`INSERT INTO email_verification_tokens(token,user_id,expires_at) VALUES($1,$2,$3)
		 ON CONFLICT(token) DO UPDATE SET user_id=EXCLUDED.user_id, expires_at=EXCLUDED.expires_at`,
		token, userID, expiresAt,
	)
	return err
}

// GetEmailVerificationToken returns (userID, expiresAt) for the given token.
func (d *DB) GetEmailVerificationToken(token string) (string, time.Time, error) {
	var userID string
	var exp time.Time
	err := d.conn.QueryRow(
		`SELECT user_id, expires_at FROM email_verification_tokens WHERE token=$1`, token,
	).Scan(&userID, &exp)
	if err == sql.ErrNoRows {
		return "", time.Time{}, nil
	}
	return userID, exp, err
}

// DeleteEmailVerificationToken removes a used/expired token.
func (d *DB) DeleteEmailVerificationToken(token string) error {
	_, err := d.conn.Exec(`DELETE FROM email_verification_tokens WHERE token=$1`, token)
	return err
}

func (d *DB) CountUsers() (int, error) {
	var n int
	err := d.conn.QueryRow(`SELECT COUNT(*) FROM users`).Scan(&n)
	return n, err
}

// ── Orgs ──────────────────────────────────────────────────────────────────────

func (d *DB) GetOrgByName(name string) (*models.Org, error) {
	o := &models.Org{}
	err := d.conn.QueryRow(
		`SELECT id,name,display_name,description,created_at FROM orgs WHERE name=$1`, name,
	).Scan(&o.ID, &o.Name, &o.DisplayName, &o.Description, &o.CreatedAt)
	if err == sql.ErrNoRows {
		return nil, nil
	}
	return o, err
}

func (d *DB) GetOrgByID(id string) (*models.Org, error) {
	o := &models.Org{}
	err := d.conn.QueryRow(
		`SELECT id,name,display_name,description,created_at FROM orgs WHERE id=$1`, id,
	).Scan(&o.ID, &o.Name, &o.DisplayName, &o.Description, &o.CreatedAt)
	if err == sql.ErrNoRows {
		return nil, nil
	}
	return o, err
}

func (d *DB) ListOrgs() ([]*models.Org, error) {
	rows, err := d.conn.Query(
		`SELECT id,name,display_name,description,created_at FROM orgs ORDER BY name`,
	)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	return scanOrgs(rows)
}

func (d *DB) ListOrgsForUser(userID string) ([]*models.Org, error) {
	rows, err := d.conn.Query(`
		SELECT o.id,o.name,o.display_name,o.description,o.created_at
		FROM orgs o JOIN org_members m ON o.id=m.org_id
		WHERE m.user_id=$1 ORDER BY o.name`, userID)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	return scanOrgs(rows)
}

func scanOrgs(rows *sql.Rows) ([]*models.Org, error) {
	var out []*models.Org
	for rows.Next() {
		o := &models.Org{}
		if err := rows.Scan(&o.ID, &o.Name, &o.DisplayName, &o.Description, &o.CreatedAt); err != nil {
			return nil, err
		}
		out = append(out, o)
	}
	return out, rows.Err()
}

func (d *DB) GetOrgMember(orgID, userID string) (*models.OrgMember, error) {
	m := &models.OrgMember{}
	err := d.conn.QueryRow(
		`SELECT org_id,user_id,role FROM org_members WHERE org_id=$1 AND user_id=$2`, orgID, userID,
	).Scan(&m.OrgID, &m.UserID, &m.Role)
	if err == sql.ErrNoRows {
		return nil, nil
	}
	return m, err
}

func (d *DB) ListOrgMembers(orgID string) ([]*models.OrgMember, error) {
	rows, err := d.conn.Query(`
		SELECT m.org_id,m.user_id,u.username,u.email,m.role
		FROM org_members m JOIN users u ON m.user_id=u.id
		WHERE m.org_id=$1 ORDER BY m.role,u.username`, orgID)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []*models.OrgMember
	for rows.Next() {
		m := &models.OrgMember{}
		if err := rows.Scan(&m.OrgID, &m.UserID, &m.Username, &m.Email, &m.Role); err != nil {
			return nil, err
		}
		out = append(out, m)
	}
	return out, rows.Err()
}

// MemberCheck decides whether a membership change may happen, given the
// actor's and the target's current roles ("" = not a member) and the number
// of owners. A non-nil error refuses the change and is returned unchanged.
type MemberCheck func(actorRole, targetRole string, owners int) error

// ChangeMember reads the roles and the owner count, runs check, and applies
// the change (nextRole "" removes the member) in one transaction that first
// locks the org row. Concurrent changes to one org therefore run one after
// the other, and each sees the owner count the previous one left, so two
// owners removing each other at once can never leave the org without one.
func (d *DB) ChangeMember(orgID, actorID, targetID, nextRole string, check MemberCheck) (err error) {
	tx, err := d.conn.Begin()
	if err != nil {
		return err
	}
	defer func() {
		if err != nil {
			_ = tx.Rollback() // the error being returned is the one that matters
		}
	}()
	var locked string
	if err = tx.QueryRow(`SELECT id FROM orgs WHERE id=$1 FOR UPDATE`, orgID).Scan(&locked); err != nil {
		return err
	}
	role := func(userID string) (string, error) {
		var r string
		e := tx.QueryRow(`SELECT role FROM org_members WHERE org_id=$1 AND user_id=$2`, orgID, userID).Scan(&r)
		if errors.Is(e, sql.ErrNoRows) {
			return "", nil
		}
		return r, e
	}
	actorRole, err := role(actorID)
	if err != nil {
		return err
	}
	targetRole, err := role(targetID)
	if err != nil {
		return err
	}
	var owners int
	if err = tx.QueryRow(`SELECT COUNT(*) FROM org_members WHERE org_id=$1 AND role='owner'`, orgID).Scan(&owners); err != nil {
		return err
	}
	if err = check(actorRole, targetRole, owners); err != nil {
		return err
	}
	if nextRole == "" {
		_, err = tx.Exec(`DELETE FROM org_members WHERE org_id=$1 AND user_id=$2`, orgID, targetID)
	} else {
		_, err = tx.Exec(`
			INSERT INTO org_members(org_id,user_id,role) VALUES($1,$2,$3)
			ON CONFLICT(org_id,user_id) DO UPDATE SET role=EXCLUDED.role`, orgID, targetID, nextRole)
	}
	if err != nil {
		return err
	}
	return tx.Commit()
}

// CreateOrgWithOwner creates the org and makes ownerID its owner in one
// transaction: either both rows exist or neither does.
func (d *DB) CreateOrgWithOwner(o *models.Org, ownerID string) (err error) {
	tx, err := d.conn.Begin()
	if err != nil {
		return err
	}
	defer func() {
		if err != nil {
			_ = tx.Rollback() // the error being returned is the one that matters
		}
	}()
	if _, err = tx.Exec(
		`INSERT INTO orgs(id,name,display_name,description,created_at) VALUES($1,$2,$3,$4,$5)`,
		o.ID, o.Name, o.DisplayName, o.Description, o.CreatedAt,
	); err != nil {
		return err
	}
	if _, err = tx.Exec(
		`INSERT INTO org_members(org_id,user_id,role) VALUES($1,$2,'owner')`, o.ID, ownerID,
	); err != nil {
		return err
	}
	return tx.Commit()
}

// ── Packages ──────────────────────────────────────────────────────────────────

func (d *DB) CreatePackage(p *models.Package) error {
	_, err := d.conn.Exec(
		`INSERT INTO packages(id,org_id,name,description,visibility,created_by,created_at)
		 VALUES($1,$2,$3,$4,$5,$6,$7)`,
		p.ID, p.OrgID, p.Name, p.Description, p.Visibility, p.CreatedBy, p.CreatedAt,
	)
	return err
}

const packageSelectCols = `
	SELECT p.id, p.org_id, o.name, p.name, p.description, p.visibility, p.created_by, p.created_at,
	       COALESCE((SELECT v.version FROM package_versions v WHERE v.package_id=p.id AND v.deleted_at IS NULL ORDER BY v.published_at DESC LIMIT 1),''),
	       COALESCE((SELECT COUNT(*) FROM package_versions v WHERE v.package_id=p.id AND v.deleted_at IS NULL),0)
	FROM packages p JOIN orgs o ON p.org_id=o.id`

func scanPackage(row *sql.Row) (*models.Package, error) {
	p := &models.Package{}
	err := row.Scan(&p.ID, &p.OrgID, &p.OrgName, &p.Name, &p.Description,
		&p.Visibility, &p.CreatedBy, &p.CreatedAt, &p.LatestVersion, &p.VersionCount)
	if err == sql.ErrNoRows {
		return nil, nil
	}
	return p, err
}

func scanPackages(rows *sql.Rows) ([]*models.Package, error) {
	var out []*models.Package
	for rows.Next() {
		p := &models.Package{}
		if err := rows.Scan(&p.ID, &p.OrgID, &p.OrgName, &p.Name, &p.Description,
			&p.Visibility, &p.CreatedBy, &p.CreatedAt, &p.LatestVersion, &p.VersionCount); err != nil {
			return nil, err
		}
		out = append(out, p)
	}
	return out, rows.Err()
}

func (d *DB) GetPackage(orgID, name string) (*models.Package, error) {
	return scanPackage(d.conn.QueryRow(
		packageSelectCols+` WHERE p.org_id=$1 AND p.name=$2`, orgID, name,
	))
}

func (d *DB) GetPackageByID(id string) (*models.Package, error) {
	return scanPackage(d.conn.QueryRow(
		packageSelectCols+` WHERE p.id=$1`, id,
	))
}

// visibleToViewer is the one SQL rule for which packages a viewer sees: every
// public package, plus the private packages of the organizations the user $1
// belongs to (empty for an anonymous viewer), limited to organization $2 for
// an org-bound token (empty when unbound). It must stay in step with
// handlers.canSee.
const visibleToViewer = `(p.visibility = 'public' OR (
	$1 <> '' AND EXISTS (SELECT 1 FROM org_members m WHERE m.org_id = p.org_id AND m.user_id = $1)
	AND ($2 = '' OR p.org_id = $2)))`

// ListPackages returns the packages a viewer may see: every public package,
// plus the private packages of organizations userID belongs to ("" = an
// anonymous viewer, public only), limited to orgID when the viewer uses an
// org-bound token.
func (d *DB) ListPackages(search, userID, orgID string) ([]*models.Package, error) {
	q := packageSelectCols + ` WHERE ` + visibleToViewer
	args := []interface{}{userID, orgID}
	if search != "" {
		q += ` AND (p.name ILIKE $3 OR o.name ILIKE $3 OR p.description ILIKE $3)`
		args = append(args, "%"+search+"%")
	}
	q += ` ORDER BY p.created_at DESC LIMIT 100`

	rows, err := d.conn.Query(q, args...)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	return scanPackages(rows)
}

// ListPackagesForOrg returns the packages of orgID that the viewer may see
// (userID and tokenOrgID as for ListPackages).
func (d *DB) ListPackagesForOrg(orgID, userID, tokenOrgID string) ([]*models.Package, error) {
	rows, err := d.conn.Query(
		packageSelectCols+` WHERE `+visibleToViewer+` AND p.org_id=$3 ORDER BY p.name`,
		userID, tokenOrgID, orgID,
	)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	return scanPackages(rows)
}

func (d *DB) CountPackages() (int, error) {
	var n int
	err := d.conn.QueryRow(`SELECT COUNT(*) FROM packages`).Scan(&n)
	return n, err
}

// ── Package Versions ──────────────────────────────────────────────────────────

func (d *DB) CreatePackageVersion(v *models.PackageVersion) error {
	_, err := d.conn.Exec(`
		INSERT INTO package_versions(id,package_id,version,tarball_key,tarball_sha,tarball_size,manifest,published_by,published_at)
		VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)`,
		v.ID, v.PackageID, v.Version, v.TarballKey, v.TarballSHA,
		v.TarballSize, v.Manifest, v.PublishedBy, v.PublishedAt,
	)
	return err
}

const versionSelectCols = `
	SELECT id,package_id,version,tarball_key,tarball_sha,tarball_size,manifest,deprecated,published_by,published_at,deleted_at
	FROM package_versions`

func scanVersion(row *sql.Row) (*models.PackageVersion, error) {
	pv := &models.PackageVersion{}
	var dep sql.NullString
	err := row.Scan(&pv.ID, &pv.PackageID, &pv.Version, &pv.TarballKey, &pv.TarballSHA,
		&pv.TarballSize, &pv.Manifest, &dep, &pv.PublishedBy, &pv.PublishedAt, &pv.DeletedAt)
	if err == sql.ErrNoRows {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	if dep.Valid {
		pv.Deprecated = dep.String
	}
	return pv, nil
}

func (d *DB) GetPackageVersion(packageID, version string) (*models.PackageVersion, error) {
	return scanVersion(d.conn.QueryRow(
		versionSelectCols+` WHERE package_id=$1 AND version=$2`, packageID, version,
	))
}

func (d *DB) ListPackageVersions(packageID string) ([]*models.PackageVersion, error) {
	rows, err := d.conn.Query(
		versionSelectCols+` WHERE package_id=$1 AND deleted_at IS NULL ORDER BY published_at DESC`, packageID,
	)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []*models.PackageVersion
	for rows.Next() {
		pv := &models.PackageVersion{}
		var dep sql.NullString
		if err := rows.Scan(&pv.ID, &pv.PackageID, &pv.Version, &pv.TarballKey, &pv.TarballSHA,
			&pv.TarballSize, &pv.Manifest, &dep, &pv.PublishedBy, &pv.PublishedAt, &pv.DeletedAt); err != nil {
			return nil, err
		}
		if dep.Valid {
			pv.Deprecated = dep.String
		}
		out = append(out, pv)
	}
	return out, rows.Err()
}

func (d *DB) DeprecatePackageVersion(packageID, version, message string) error {
	_, err := d.conn.Exec(
		`UPDATE package_versions SET deprecated=$1 WHERE package_id=$2 AND version=$3`,
		message, packageID, version,
	)
	return err
}

// DeletePackageVersion marks a version deleted. The row stays as a tombstone:
// UNIQUE (package_id, version) then refuses any later publish of the same
// number, so a lockfile's sha256 for it can never match different bytes.
// It reports false when no live version matched (already deleted, for
// example by a concurrent delete).
func (d *DB) DeletePackageVersion(packageID, version string) (bool, error) {
	res, err := d.conn.Exec(
		`UPDATE package_versions SET deleted_at = NOW()
		 WHERE package_id=$1 AND version=$2 AND deleted_at IS NULL`, packageID, version,
	)
	if err != nil {
		return false, err
	}
	n, err := res.RowsAffected()
	return n == 1, err
}

// ── Tokens ────────────────────────────────────────────────────────────────────

func (d *DB) CreateToken(t *models.Token) error {
	scopes, _ := json.Marshal(t.Scopes)
	_, err := d.conn.Exec(`
		INSERT INTO tokens(id,user_id,org_id,parent_token_id,name,token_hash,scopes,expires_at,created_at)
		VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)`,
		t.ID, t.UserID, nullStr(t.OrgID), nullStr(t.ParentID), t.Name, t.TokenHash, string(scopes), t.ExpiresAt, t.CreatedAt,
	)
	return err
}

func (d *DB) GetTokenByHash(hash string) (*models.Token, error) {
	t := &models.Token{}
	var scopesJSON string
	var orgID sql.NullString
	err := d.conn.QueryRow(`
		SELECT id,user_id,org_id,name,token_hash,scopes,expires_at,last_used,created_at
		FROM tokens WHERE token_hash=$1`, hash,
	).Scan(&t.ID, &t.UserID, &orgID, &t.Name, &t.TokenHash, &scopesJSON,
		&t.ExpiresAt, &t.LastUsed, &t.CreatedAt)
	if err == sql.ErrNoRows {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	if orgID.Valid {
		t.OrgID = orgID.String
	}
	json.Unmarshal([]byte(scopesJSON), &t.Scopes)
	return t, nil
}

func (d *DB) ListTokensForUser(userID string) ([]*models.Token, error) {
	return d.listTokens(`WHERE user_id=$1`, userID)
}

// ListChildTokens returns the tokens that the API token parentID created.
func (d *DB) ListChildTokens(userID, parentID string) ([]*models.Token, error) {
	return d.listTokens(`WHERE user_id=$1 AND parent_token_id=$2`, userID, parentID)
}

func (d *DB) listTokens(where string, args ...any) ([]*models.Token, error) {
	rows, err := d.conn.Query(`
		SELECT id,user_id,org_id,parent_token_id,name,token_hash,scopes,expires_at,last_used,created_at
		FROM tokens `+where+` ORDER BY created_at DESC`, args...)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []*models.Token
	for rows.Next() {
		t := &models.Token{}
		var scopesJSON string
		var orgID, parentID sql.NullString
		if err := rows.Scan(&t.ID, &t.UserID, &orgID, &parentID, &t.Name, &t.TokenHash, &scopesJSON,
			&t.ExpiresAt, &t.LastUsed, &t.CreatedAt); err != nil {
			return nil, err
		}
		t.OrgID = orgID.String
		t.ParentID = parentID.String
		json.Unmarshal([]byte(scopesJSON), &t.Scopes)
		out = append(out, t)
	}
	return out, rows.Err()
}

func (d *DB) DeleteToken(id, userID string) error {
	_, err := d.conn.Exec(
		`DELETE FROM tokens WHERE id=$1 AND user_id=$2`, id, userID,
	)
	return err
}

// DeleteChildToken deletes token id only if the API token parentID created it.
func (d *DB) DeleteChildToken(id, userID, parentID string) error {
	_, err := d.conn.Exec(
		`DELETE FROM tokens WHERE id=$1 AND user_id=$2 AND parent_token_id=$3`, id, userID, parentID,
	)
	return err
}

func (d *DB) TouchToken(id string) {
	d.conn.Exec(`UPDATE tokens SET last_used=NOW() WHERE id=$1`, id)
}

func (d *DB) CountTokens() (int, error) {
	var n int
	err := d.conn.QueryRow(`SELECT COUNT(*) FROM tokens`).Scan(&n)
	return n, err
}

// ── Stats ─────────────────────────────────────────────────────────────────────

type Stats struct {
	Users    int `json:"users"`
	Orgs     int `json:"orgs"`
	Packages int `json:"packages"`
	Versions int `json:"versions"`
}

func (d *DB) GetStats() (Stats, error) {
	s := Stats{}
	err := d.conn.QueryRow(`SELECT
		(SELECT COUNT(*) FROM users),
		(SELECT COUNT(*) FROM orgs),
		(SELECT COUNT(*) FROM packages),
		(SELECT COUNT(*) FROM package_versions WHERE deleted_at IS NULL)`,
	).Scan(&s.Users, &s.Orgs, &s.Packages, &s.Versions)
	return s, err
}

// ── helpers ───────────────────────────────────────────────────────────────────

func nullStr(s string) interface{} {
	if s == "" {
		return nil
	}
	return s
}

// Package db provides the PostgreSQL database layer for the Veld Registry.
package db

import (
	"context"
	"crypto/sha256"
	"database/sql"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io/fs"
	"sync/atomic"
	"time"

	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
	"github.com/Adhamzineldin/Veld/registry/internal/server/secretbox"
	"github.com/lib/pq"
)

// IsUniqueViolation reports whether err is PostgreSQL's unique_violation
// (23505): the row already exists. Handlers answer 409 instead of 500.
func IsUniqueViolation(err error) bool {
	var pqErr *pq.Error
	return errors.As(err, &pqErr) && pqErr.Code == "23505"
}

// DB wraps *sql.DB with all registry query methods.
type DB struct {
	conn         *sql.DB
	sessionSweep atomic.Int64   // UnixNano of the last sweep of ended sessions
	totpBox      *secretbox.Box // seals two-factor secrets at rest; nil: stored plain
}

// Open connects to PostgreSQL at dsn and applies the embedded schema migrations.
// dsn example: "postgres://user:pass@localhost:5432/veld?sslmode=disable"
func Open(dsn string) (*DB, error) {
	return openWith(dsn, migrationFiles, "migrations")
}

// OpenExisting connects to a database that must already hold the full schema.
// Every connection is read-only, and it never creates or changes schema: a database with no ledger, or one missing
// a migration this binary ships, is an error. Operator tools that only read
// (verify) use it, so running them cannot migrate a live database.
func OpenExisting(dsn string) (*DB, error) {
	return openExistingWith(dsn, migrationFiles, "migrations")
}

// connect opens the pool for dsn and checks that PostgreSQL answers.
func connect(dsn string) (*sql.DB, error) {
	conn, err := sql.Open("postgres", dsn)
	if err != nil {
		return nil, err
	}
	conn.SetMaxOpenConns(25)
	conn.SetMaxIdleConns(5)
	conn.SetConnMaxLifetime(5 * time.Minute)
	if err := conn.Ping(); err != nil {
		_ = conn.Close()
		return nil, fmt.Errorf("cannot reach postgres: %w", err)
	}
	return conn, nil
}

// openWith is Open with the migration source injected, for tests.
func openWith(dsn string, fsys fs.FS, dir string) (*DB, error) {
	conn, err := connect(dsn)
	if err != nil {
		return nil, err
	}
	migs, err := loadMigrations(fsys, dir)
	if err == nil {
		err = applyMigrations(context.Background(), conn, migs)
	}
	if err != nil {
		_ = conn.Close()
		return nil, fmt.Errorf("migrate: %w", err)
	}
	return &DB{conn: conn}, nil
}

// openExistingWith is OpenExisting with the migration source injected, for tests.
func openExistingWith(dsn string, fsys fs.FS, dir string) (*DB, error) {
	roDSN, err := readOnlyDSN(dsn)
	if err != nil {
		return nil, err
	}
	conn, err := connect(roDSN)
	if err != nil {
		return nil, err
	}
	migs, err := loadMigrations(fsys, dir)
	if err == nil {
		err = checkMigrated(context.Background(), conn, migs)
	}
	if err != nil {
		_ = conn.Close()
		return nil, err
	}
	return &DB{conn: conn}, nil
}

// Close shuts down the connection pool.
func (d *DB) Close() error { return d.conn.Close() }

// ── Users ─────────────────────────────────────────────────────────────────────

const userSelectCols = `SELECT id,email,username,password_hash,email_verified,totp_enabled,totp_secret,pending_totp_secret,created_at FROM users`

func (d *DB) CreateUser(u *models.User) error {
	_, err := d.conn.Exec(
		`INSERT INTO users(id,email,username,password_hash,email_verified,created_at) VALUES($1,$2,$3,$4,$5,$6)`,
		u.ID, u.Email, u.Username, u.PasswordHash, u.EmailVerified, u.CreatedAt,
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
	if err := d.openTOTPSecrets(u); err != nil {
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
	sealed, err := d.totpBox.Seal(userID, secret)
	if err != nil {
		return err
	}
	_, err = d.conn.Exec(`UPDATE users SET pending_totp_secret=$1 WHERE id=$2`, sealed, userID)
	return err
}

// ConfirmTOTP promotes pending_totp_secret to totp_secret, enables TOTP,
// records step as the last accepted time step, and audits the enable in the
// same transaction.
func (d *DB) ConfirmTOTP(userID string, step int64, ev AuditEntry) error {
	return d.inTx(func(tx *sql.Tx) error {
		if _, err := tx.Exec(`
			UPDATE users SET totp_secret=pending_totp_secret, pending_totp_secret='', totp_enabled=true,
				totp_last_step=$2
			WHERE id=$1`, userID, step); err != nil {
			return err
		}
		ev.ActorID, ev.Action = userID, ActionTOTPEnable
		return recordAudit(tx, ev)
	})
}

// AdvanceTOTPStep records step as the user's last accepted TOTP step. It reports
// false when that step is not later than the one already recorded, which means
// the code was used before and must be refused.
func (d *DB) AdvanceTOTPStep(userID string, step int64) (bool, error) {
	res, err := d.conn.Exec(`UPDATE users SET totp_last_step=$2 WHERE id=$1 AND totp_last_step < $2`, userID, step)
	if err != nil {
		return false, err
	}
	n, err := res.RowsAffected()
	return n == 1, err
}

// DisableTOTP clears the TOTP secret and disables TOTP for a user. The audit
// row is written only when TOTP was actually on.
func (d *DB) DisableTOTP(userID string, ev AuditEntry) error {
	return d.inTx(func(tx *sql.Tx) error {
		var wasEnabled bool
		err := tx.QueryRow(`SELECT totp_enabled FROM users WHERE id=$1 FOR UPDATE`, userID).Scan(&wasEnabled)
		if err == sql.ErrNoRows { // the account was deleted: nothing to disable
			return nil
		}
		if err != nil {
			return err
		}
		if _, err := tx.Exec(
			`UPDATE users SET totp_enabled=false, totp_secret='', pending_totp_secret='' WHERE id=$1`, userID,
		); err != nil {
			return err
		}
		if !wasEnabled {
			return nil
		}
		ev.ActorID, ev.Action = userID, ActionTOTPDisable
		return recordAudit(tx, ev)
	})
}

// hashVerificationToken is the form in which a verification token is stored:
// the SHA-256 of the emailed value, in hex. The emailed value is never stored.
func hashVerificationToken(token string) string {
	sum := sha256.Sum256([]byte(token))
	return hex.EncodeToString(sum[:])
}

// CreateEmailVerificationToken stores a one-time email verification token. The
// database holds only its hash.
func (d *DB) CreateEmailVerificationToken(token, userID string, expiresAt time.Time) error {
	_, err := d.conn.Exec(
		`INSERT INTO email_verification_tokens(token,user_id,expires_at) VALUES($1,$2,$3)
		 ON CONFLICT(token) DO UPDATE SET user_id=EXCLUDED.user_id, expires_at=EXCLUDED.expires_at`,
		hashVerificationToken(token), userID, expiresAt,
	)
	return err
}

// GetEmailVerificationToken returns (userID, expiresAt) for the given token.
func (d *DB) GetEmailVerificationToken(token string) (string, time.Time, error) {
	var userID string
	var exp time.Time
	err := d.conn.QueryRow(
		`SELECT user_id, expires_at FROM email_verification_tokens WHERE token=$1`, hashVerificationToken(token),
	).Scan(&userID, &exp)
	if err == sql.ErrNoRows {
		return "", time.Time{}, nil
	}
	return userID, exp, err
}

// DeleteEmailVerificationToken removes a used/expired token.
func (d *DB) DeleteEmailVerificationToken(token string) error {
	_, err := d.conn.Exec(`DELETE FROM email_verification_tokens WHERE token=$1`, hashVerificationToken(token))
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
		`SELECT id,name,display_name,description,created_at,default_visibility FROM orgs WHERE name=$1`, name,
	).Scan(&o.ID, &o.Name, &o.DisplayName, &o.Description, &o.CreatedAt, &o.DefaultVisibility)
	if err == sql.ErrNoRows {
		return nil, nil
	}
	return o, err
}

func (d *DB) GetOrgByID(id string) (*models.Org, error) {
	o := &models.Org{}
	err := d.conn.QueryRow(
		`SELECT id,name,display_name,description,created_at,default_visibility FROM orgs WHERE id=$1`, id,
	).Scan(&o.ID, &o.Name, &o.DisplayName, &o.Description, &o.CreatedAt, &o.DefaultVisibility)
	if err == sql.ErrNoRows {
		return nil, nil
	}
	return o, err
}

func (d *DB) ListOrgs() ([]*models.Org, error) {
	rows, err := d.conn.Query(
		`SELECT id,name,display_name,description,created_at,default_visibility FROM orgs ORDER BY name`,
	)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	return scanOrgs(rows)
}

func (d *DB) ListOrgsForUser(userID string) ([]*models.Org, error) {
	rows, err := d.conn.Query(`
		SELECT o.id,o.name,o.display_name,o.description,o.created_at,o.default_visibility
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
		if err := rows.Scan(&o.ID, &o.Name, &o.DisplayName, &o.Description, &o.CreatedAt, &o.DefaultVisibility); err != nil {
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

// withLockedOrg runs fn in one transaction that first locks the org row.
// Membership changes to one org therefore run one after the other, and each
// sees the state the previous one left behind.
func (d *DB) withLockedOrg(orgID string, fn func(tx *sql.Tx) error) error {
	return d.inTx(func(tx *sql.Tx) error {
		var locked string
		if err := tx.QueryRow(`SELECT id FROM orgs WHERE id=$1 FOR UPDATE`, orgID).Scan(&locked); err != nil {
			return err
		}
		return fn(tx)
	})
}

// roleOf returns the user's role in the org, "" when the user is not a member.
func roleOf(tx *sql.Tx, orgID, userID string) (string, error) {
	var r string
	err := tx.QueryRow(`SELECT role FROM org_members WHERE org_id=$1 AND user_id=$2`, orgID, userID).Scan(&r)
	if errors.Is(err, sql.ErrNoRows) {
		return "", nil
	}
	return r, err
}

// ChangeMember reads the roles and the owner count, runs check, and applies
// the change (nextRole "" removes the member) in one locked transaction.
// Two owners removing each other at once can never leave the org without one.
// A change that moves a member to another role, adds or removes one, is
// audited in the same transaction; a no-op is not.
func (d *DB) ChangeMember(orgID, actorID, targetID, nextRole string, check MemberCheck, ev AuditEntry) error {
	return d.withLockedOrg(orgID, func(tx *sql.Tx) error {
		actorRole, err := roleOf(tx, orgID, actorID)
		if err != nil {
			return err
		}
		targetRole, err := roleOf(tx, orgID, targetID)
		if err != nil {
			return err
		}
		var owners int
		if err := tx.QueryRow(`SELECT COUNT(*) FROM org_members WHERE org_id=$1 AND role='owner'`, orgID).Scan(&owners); err != nil {
			return err
		}
		if err := check(actorRole, targetRole, owners); err != nil {
			return err
		}
		if err := writeMemberRole(tx, orgID, targetID, nextRole); err != nil {
			return err
		}
		if targetRole == nextRole {
			return nil
		}
		return recordAudit(tx, memberEntry(ev, orgID, actorID, targetRole, nextRole))
	})
}

// writeMemberRole sets the user's role in the org; "" removes the membership.
func writeMemberRole(tx *sql.Tx, orgID, userID, role string) error {
	if role == "" {
		_, err := tx.Exec(`DELETE FROM org_members WHERE org_id=$1 AND user_id=$2`, orgID, userID)
		return err
	}
	_, err := tx.Exec(`
		INSERT INTO org_members(org_id,user_id,role) VALUES($1,$2,$3)
		ON CONFLICT(org_id,user_id) DO UPDATE SET role=EXCLUDED.role`, orgID, userID, role)
	return err
}

// TransferCheck decides whether a transfer of ownership may happen, given the
// actor's and the target's current roles ("" = not a member) and whether they
// are the same user. A non-nil error refuses the transfer.
type TransferCheck func(actorRole, targetRole string, self bool) error

// TransferOwnership makes targetID the owner and actorID an admin, under the
// org's row lock, so concurrent transfers run one after the other and each
// one checks the roles the previous one left. The target is promoted before
// the actor steps down, so the org never lacks an owner. It is audited in the
// same transaction.
func (d *DB) TransferOwnership(orgID, actorID, targetID string, check TransferCheck, ev AuditEntry) error {
	return d.withLockedOrg(orgID, func(tx *sql.Tx) error {
		actorRole, err := roleOf(tx, orgID, actorID)
		if err != nil {
			return err
		}
		targetRole, err := roleOf(tx, orgID, targetID)
		if err != nil {
			return err
		}
		if err := check(actorRole, targetRole, actorID == targetID); err != nil {
			return err
		}
		if err := writeMemberRole(tx, orgID, targetID, "owner"); err != nil {
			return err
		}
		if err := writeMemberRole(tx, orgID, actorID, "admin"); err != nil {
			return err
		}
		ev.ActorID, ev.OrgID, ev.Action = actorID, orgID, ActionOwnerTransfer
		ev.Detail = map[string]any{"previous_role": targetRole, "actor_previous_role": actorRole,
			"actor_new_role": "admin", "target_new_role": "owner"}
		return recordAudit(tx, ev)
	})
}

// CreateOrgWithOwner creates the org and makes ownerID its owner in one
// transaction, with its audit row: either all of them exist or none does.
func (d *DB) CreateOrgWithOwner(o *models.Org, ownerID string, ev AuditEntry) error {
	return d.inTx(func(tx *sql.Tx) error {
		if _, err := tx.Exec(
			`INSERT INTO orgs(id,name,display_name,description,created_at) VALUES($1,$2,$3,$4,$5)`,
			o.ID, o.Name, o.DisplayName, o.Description, o.CreatedAt,
		); err != nil {
			return err
		}
		if _, err := tx.Exec(`INSERT INTO org_members(org_id,user_id,role) VALUES($1,$2,'owner')`, o.ID, ownerID); err != nil {
			return err
		}
		ev.ActorID, ev.OrgID, ev.Action, ev.Target = ownerID, o.ID, ActionOrgCreate, o.Name
		return recordAudit(tx, ev)
	})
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
	       COALESCE((SELECT v.version FROM package_versions v WHERE v.package_id=p.id AND v.deleted_at IS NULL AND v.yanked_at IS NULL ORDER BY v.published_at DESC LIMIT 1),''),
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

const versionSelectCols = `
	SELECT id,package_id,version,tarball_key,tarball_sha,tarball_size,manifest,deprecated,published_by,published_at,deleted_at,yanked_at,yank_reason,sunset_at,kind,consumes,check_status,check_breaking,check_previous,signatures
	FROM package_versions`

// rowScanner is the part of *sql.Row and *sql.Rows that scanVersionRow reads.
type rowScanner interface {
	Scan(dest ...any) error
}

// scanVersionRow reads one row of versionSelectCols.
func scanVersionRow(s rowScanner) (*models.PackageVersion, error) {
	pv := &models.PackageVersion{}
	var dep sql.NullString
	var consumes, signatures string
	err := s.Scan(&pv.ID, &pv.PackageID, &pv.Version, &pv.TarballKey, &pv.TarballSHA,
		&pv.TarballSize, &pv.Manifest, &dep, &pv.PublishedBy, &pv.PublishedAt, &pv.DeletedAt,
		&pv.YankedAt, &pv.YankReason, &pv.SunsetAt, &pv.Kind, &consumes,
		&pv.CheckStatus, &pv.CheckBreaking, &pv.CheckPrevious, &signatures)
	if err != nil {
		return nil, err
	}
	if dep.Valid {
		pv.Deprecated = dep.String
	}
	if err := json.Unmarshal([]byte(consumes), &pv.Consumes); err != nil {
		return nil, fmt.Errorf("stored consumes of %s@%s: %w", pv.PackageID, pv.Version, err)
	}
	if err := json.Unmarshal([]byte(signatures), &pv.Signatures); err != nil {
		return nil, fmt.Errorf("stored signatures of %s@%s: %w", pv.PackageID, pv.Version, err)
	}
	return pv, nil
}

func scanVersion(row *sql.Row) (*models.PackageVersion, error) {
	pv, err := scanVersionRow(row)
	if err == sql.ErrNoRows {
		return nil, nil
	}
	return pv, err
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
		pv, err := scanVersionRow(rows)
		if err != nil {
			return nil, err
		}
		out = append(out, pv)
	}
	return out, rows.Err()
}

// SetVersionYank yanks a live version (yank true) or restores it. It reports
// false when the version is missing, deleted, or already in that state. A real
// change is audited in the same transaction; a refused one records nothing.
func (d *DB) SetVersionYank(packageID, version string, yank bool, reason string, ev AuditEntry) (bool, error) {
	changed := false
	err := d.inTx(func(tx *sql.Tx) error {
		var res sql.Result
		var err error
		if yank {
			res, err = tx.Exec(`UPDATE package_versions SET yanked_at = NOW(), yank_reason = $3
				WHERE package_id=$1 AND version=$2 AND deleted_at IS NULL AND yanked_at IS NULL`,
				packageID, version, reason)
			ev.Action, ev.Detail = ActionVersionYank, map[string]any{"reason": reason}
		} else {
			res, err = tx.Exec(`UPDATE package_versions SET yanked_at = NULL, yank_reason = ''
				WHERE package_id=$1 AND version=$2 AND deleted_at IS NULL AND yanked_at IS NOT NULL`,
				packageID, version)
			ev.Action = ActionVersionUnyank
		}
		if err != nil {
			return err
		}
		n, err := res.RowsAffected()
		if err != nil || n != 1 {
			return err
		}
		changed = true
		return recordAudit(tx, ev)
	})
	return changed && err == nil, err
}

func (d *DB) DeprecatePackageVersion(packageID, version, message string, ev AuditEntry) error {
	return d.inTx(func(tx *sql.Tx) error {
		res, err := tx.Exec(
			`UPDATE package_versions SET deprecated=$1,
			    sunset_at = CASE WHEN $1 = '' THEN NULL ELSE sunset_at END
			 WHERE package_id=$2 AND version=$3`,
			message, packageID, version,
		)
		if err != nil {
			return err
		}
		if n, err := res.RowsAffected(); err != nil || n == 0 {
			return err
		}
		ev.Action = ActionVersionDeprecate
		return recordAudit(tx, ev)
	})
}

// ── Tokens ────────────────────────────────────────────────────────────────────

func (d *DB) CreateToken(t *models.Token, ev AuditEntry) error {
	scopes, _ := json.Marshal(t.Scopes)
	return d.inTx(func(tx *sql.Tx) error {
		if _, err := tx.Exec(`
			INSERT INTO tokens(id,user_id,org_id,parent_token_id,name,token_hash,scopes,expires_at,created_at)
			VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)`,
			t.ID, t.UserID, nullStr(t.OrgID), nullStr(t.ParentID), t.Name, t.TokenHash, string(scopes), t.ExpiresAt, t.CreatedAt,
		); err != nil {
			return err
		}
		// The hash and the plain value never reach the audit row.
		ev.ActorID, ev.OrgID, ev.Action, ev.Target = t.UserID, t.OrgID, ActionTokenCreate, t.ID
		ev.Detail = map[string]any{"name": t.Name, "scopes": t.Scopes, "parent_token_id": t.ParentID}
		return recordAudit(tx, ev)
	})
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

func (d *DB) DeleteToken(id, userID string, ev AuditEntry) error {
	return d.deleteToken(`id=$1 AND user_id=$2`, []any{id, userID}, userID, ev)
}

// DeleteChildToken deletes token id only if the API token parentID created it.
func (d *DB) DeleteChildToken(id, userID, parentID string, ev AuditEntry) error {
	return d.deleteToken(`id=$1 AND user_id=$2 AND parent_token_id=$3`, []any{id, userID, parentID}, userID, ev)
}

// deleteToken deletes the token that where selects and records it, in one
// transaction. Nothing matching means nothing deleted and nothing audited.
func (d *DB) deleteToken(where string, args []any, actorID string, ev AuditEntry) error {
	return d.inTx(func(tx *sql.Tx) error {
		var id, name string
		var orgID sql.NullString
		err := tx.QueryRow(`DELETE FROM tokens WHERE `+where+` RETURNING id, org_id, name`, args...).
			Scan(&id, &orgID, &name)
		if errors.Is(err, sql.ErrNoRows) {
			return nil
		}
		if err != nil {
			return err
		}
		ev.ActorID, ev.OrgID, ev.Action, ev.Target = actorID, orgID.String, ActionTokenDelete, id
		ev.Detail = map[string]any{"name": name}
		return recordAudit(tx, ev)
	})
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

// GetStats counts the registry for the public statistics page. Packages and
// versions are counted only for public packages, so the numbers never reveal
// how many private packages exist.
func (d *DB) GetStats() (Stats, error) {
	s := Stats{}
	err := d.conn.QueryRow(`SELECT
		(SELECT COUNT(*) FROM users),
		(SELECT COUNT(*) FROM orgs),
		(SELECT COUNT(*) FROM packages WHERE visibility = 'public'),
		(SELECT COUNT(*) FROM package_versions v JOIN packages p ON p.id = v.package_id
			WHERE v.deleted_at IS NULL AND p.visibility = 'public')`,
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

// CreateUserAudited stores u and records the creation in the same transaction.
// It is for accounts made by an operator, who is not a user, so the audit row
// has no actor. The row names the account by its username and never holds the
// email address or the password.
func (d *DB) CreateUserAudited(u *models.User, ev AuditEntry) error {
	return d.inTx(func(tx *sql.Tx) error {
		if _, err := tx.Exec(
			`INSERT INTO users(id,email,username,password_hash,email_verified,created_at) VALUES($1,$2,$3,$4,$5,$6)`,
			u.ID, u.Email, u.Username, u.PasswordHash, u.EmailVerified, u.CreatedAt,
		); err != nil {
			return err
		}
		ev.Action, ev.Target = ActionUserCreate, u.Username
		ev.Detail = map[string]any{"user_id": u.ID, "email_verified": u.EmailVerified}
		return recordAudit(tx, ev)
	})
}

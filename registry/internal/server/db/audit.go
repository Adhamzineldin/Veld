package db

import (
	"database/sql"
	"encoding/json"
	"fmt"

	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

// Action names stored in audit_events.action.
const (
	ActionOrgCreate        = "org.create"
	ActionMemberAdd        = "member.add"
	ActionMemberRole       = "member.role"
	ActionMemberRemove     = "member.remove"
	ActionOwnerTransfer    = "org.transfer"
	ActionTokenCreate      = "token.create"
	ActionTokenDelete      = "token.delete"
	ActionPackagePublish   = "package.publish"
	ActionVersionDelete    = "version.delete"
	ActionVersionDeprecate = "version.deprecate"
	ActionTOTPEnable       = "totp.enable"
	ActionTOTPDisable      = "totp.disable"
	ActionPackageVisible   = "package.visibility"
	ActionOrgDefaultVis    = "org.default_visibility"
	ActionVersionYank      = "version.yank"
	ActionVersionUnyank    = "version.unyank"
	ActionDeploymentRecord = "deployment.record"
	ActionPasswordChange   = "password.change"
	ActionLogoutAll        = "session.logout_all"
	ActionUserCreate       = "user.create"
)

// AuditEntry is what a caller asks the database to record. The database layer
// fills in what it knows for certain (the org, the action) inside the same
// transaction as the change. Detail holds ids, names, roles, scopes and
// versions only: never a password, a token, a token hash or an email address.
type AuditEntry struct {
	ActorID string
	OrgID   string // "" for account-level events
	Action  string
	Target  string
	IP      string
	Detail  map[string]any
}

// execer is the part of *sql.DB and *sql.Tx that recordAudit needs.
type execer interface {
	Exec(query string, args ...any) (sql.Result, error)
}

// recordAudit inserts one audit row through ex. Call it with a transaction so
// that the row exists if and only if the change it describes was committed.
func recordAudit(ex execer, e AuditEntry) error {
	detail := e.Detail
	if detail == nil {
		detail = map[string]any{}
	}
	raw, err := json.Marshal(detail)
	if err != nil {
		return fmt.Errorf("audit detail: %w", err)
	}
	_, err = ex.Exec(
		`INSERT INTO audit_events(actor_id,org_id,action,target,ip,detail) VALUES($1,$2,$3,$4,$5,$6)`,
		e.ActorID, nullStr(e.OrgID), e.Action, e.Target, e.IP, string(raw),
	)
	return err
}

// inTx runs fn in one transaction: it commits when fn succeeds and rolls back
// when fn or the commit fails.
func (d *DB) inTx(fn func(tx *sql.Tx) error) (err error) {
	tx, err := d.conn.Begin()
	if err != nil {
		return err
	}
	defer func() {
		if err != nil {
			_ = tx.Rollback() // the error being returned is the one that matters
		}
	}()
	if err = fn(tx); err != nil {
		return err
	}
	return tx.Commit()
}

// ListAuditEvents returns up to limit events of one org, newest first. The caller
// bounds limit. before is the id of the last event of the previous page (0 for
// the first page).
func (d *DB) ListAuditEvents(orgID string, before int64, limit int) ([]*models.AuditEvent, error) {
	if limit < 1 {
		return nil, fmt.Errorf("audit page limit %d must be at least 1", limit)
	}
	rows, err := d.conn.Query(`
		SELECT e.id, e.created_at, e.actor_id, COALESCE(u.username,''), e.action, e.target, e.ip, e.detail::text
		FROM audit_events e LEFT JOIN users u ON u.id = e.actor_id
		WHERE e.org_id = $1 AND ($2::bigint = 0 OR e.id < $2::bigint)
		ORDER BY e.id DESC LIMIT $3`, orgID, before, limit)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []*models.AuditEvent
	for rows.Next() {
		ev := &models.AuditEvent{}
		var detail string
		if err := rows.Scan(&ev.ID, &ev.CreatedAt, &ev.ActorID, &ev.Actor, &ev.Action, &ev.Target, &ev.IP, &detail); err != nil {
			return nil, err
		}
		ev.Detail = json.RawMessage(detail)
		out = append(out, ev)
	}
	return out, rows.Err()
}

// memberEntry completes the audit entry of a membership change from the role
// before and after it ("" = not a member).
func memberEntry(ev AuditEntry, orgID, actorID, before, after string) AuditEntry {
	ev.ActorID, ev.OrgID = actorID, orgID
	ev.Detail = map[string]any{"role": after, "previous_role": before}
	switch {
	case after == "":
		ev.Action = ActionMemberRemove
	case before == "":
		ev.Action = ActionMemberAdd
	default:
		ev.Action = ActionMemberRole
	}
	return ev
}

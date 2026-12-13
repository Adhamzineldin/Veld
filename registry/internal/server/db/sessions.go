package db

import (
	"database/sql"
	"fmt"
	"time"
)

// CreateSession records a new login session of userID that ends at expiresAt.
func (d *DB) CreateSession(id, userID string, expiresAt time.Time) error {
	_, err := d.conn.Exec(
		`INSERT INTO sessions(id, user_id, expires_at) VALUES($1, $2, $3)`,
		id, userID, expiresAt,
	)
	return err
}

// SessionActive reports whether session id belongs to userID, is not revoked
// and has not expired at now.
func (d *DB) SessionActive(id, userID string, now time.Time) (bool, error) {
	var active bool
	err := d.conn.QueryRow(`
		SELECT EXISTS (
			SELECT 1 FROM sessions
			WHERE id=$1 AND user_id=$2 AND revoked_at IS NULL AND expires_at > $3
		)`, id, userID, now,
	).Scan(&active)
	if err != nil {
		return false, fmt.Errorf("session lookup: %w", err)
	}
	return active, nil
}

// RevokeSession ends one login session. Revoking an unknown or ended session
// does nothing.
func (d *DB) RevokeSession(id string) error {
	_, err := d.conn.Exec(
		`UPDATE sessions SET revoked_at=NOW() WHERE id=$1 AND revoked_at IS NULL`, id,
	)
	return err
}

// ChangePassword stores a new password hash for userID and revokes every
// session of that user except keepSessionID, in one transaction with its
// audit row. The detail holds the number of sessions ended, never the hash.
func (d *DB) ChangePassword(userID, passwordHash, keepSessionID string, ev AuditEntry) error {
	return d.inTx(func(tx *sql.Tx) error {
		if _, err := tx.Exec(`UPDATE users SET password_hash=$1, credentials_changed_at=EXTRACT(EPOCH FROM NOW())::BIGINT WHERE id=$2`, passwordHash, userID); err != nil {
			return err
		}
		res, err := tx.Exec(
			`UPDATE sessions SET revoked_at=NOW() WHERE user_id=$1 AND id<>$2 AND revoked_at IS NULL`,
			userID, keepSessionID,
		)
		if err != nil {
			return err
		}
		return recordSessionsEnded(tx, ev, userID, ActionPasswordChange, res)
	})
}

// RevokeAllSessions ends every session of userID and audits it in the same
// transaction.
func (d *DB) RevokeAllSessions(userID string, ev AuditEntry) error {
	return d.inTx(func(tx *sql.Tx) error {
		if _, err := tx.Exec(`UPDATE users SET credentials_changed_at=EXTRACT(EPOCH FROM NOW())::BIGINT WHERE id=$1`, userID); err != nil {
			return err
		}
		res, err := tx.Exec(
			`UPDATE sessions SET revoked_at=NOW() WHERE user_id=$1 AND revoked_at IS NULL`, userID,
		)
		if err != nil {
			return err
		}
		return recordSessionsEnded(tx, ev, userID, ActionLogoutAll, res)
	})
}

// recordSessionsEnded writes the account-level audit row of an event that
// ended sessions: no org, the user as the actor.
func recordSessionsEnded(tx *sql.Tx, ev AuditEntry, userID, action string, res sql.Result) error {
	n, err := res.RowsAffected()
	if err != nil {
		return err
	}
	ev.ActorID, ev.Action = userID, action
	ev.Detail = map[string]any{"sessions_ended": n}
	return recordAudit(tx, ev)
}

// CredentialsChangedAt returns when userID last changed the password or ended
// every session, in Unix seconds; 0 means never (or no such user).
func (d *DB) CredentialsChangedAt(userID string) (int64, error) {
	var at int64
	err := d.conn.QueryRow(`SELECT credentials_changed_at FROM users WHERE id=$1`, userID).Scan(&at)
	if err == sql.ErrNoRows {
		return 0, nil
	}
	return at, err
}

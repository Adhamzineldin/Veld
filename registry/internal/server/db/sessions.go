package db

import (
	"database/sql"
	"fmt"
	"log"
	"time"
)

// SessionGrace is how long an expired or revoked session row is kept before it
// is deleted.
const SessionGrace = 7 * 24 * time.Hour

// sweepEvery is the least time between two sweeps of ended sessions.
const sweepEvery = time.Hour

// CreateSession records a new login session of userID that ends at expiresAt.
// It also deletes sessions that ended more than SessionGrace ago, at most once
// an hour, so the table follows the live sessions instead of growing forever.
func (d *DB) CreateSession(id, userID string, expiresAt time.Time) error {
	_, err := d.conn.Exec(
		`INSERT INTO sessions(id, user_id, expires_at) VALUES($1, $2, $3)`,
		id, userID, expiresAt,
	)
	if err == nil {
		d.sweepSessions()
	}
	return err
}

// sweepSessions runs DeleteStaleSessions when the last sweep is over an hour
// old. A failed sweep is not an error of the login that triggered it.
func (d *DB) sweepSessions() {
	now := time.Now().UnixNano()
	last := d.sessionSweep.Load()
	if now-last < int64(sweepEvery) || !d.sessionSweep.CompareAndSwap(last, now) {
		return
	}
	if _, err := d.DeleteStaleSessions(time.Now().Add(-SessionGrace)); err != nil {
		log.Printf("[sessions] sweep failed: %v", err)
	}
}

// DeleteStaleSessions deletes the sessions that expired or were revoked before
// cutoff and returns how many it deleted.
func (d *DB) DeleteStaleSessions(cutoff time.Time) (int64, error) {
	res, err := d.conn.Exec(
		`DELETE FROM sessions WHERE expires_at < $1 OR revoked_at < $1`, cutoff,
	)
	if err != nil {
		return 0, fmt.Errorf("delete stale sessions: %w", err)
	}
	return res.RowsAffected()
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
		if _, err := tx.Exec(`UPDATE users SET password_hash=$1, credentials_changed_at=$3 WHERE id=$2`, passwordHash, userID, time.Now().Unix()); err != nil {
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

// The credentials-changed time is read from the application clock, the one that
// stamps JWTs, not from the database server's.
// RevokeAllSessions ends every session of userID and audits it in the same
// transaction.
func (d *DB) RevokeAllSessions(userID string, ev AuditEntry) error {
	return d.inTx(func(tx *sql.Tx) error {
		if _, err := tx.Exec(`UPDATE users SET credentials_changed_at=$2 WHERE id=$1`, userID, time.Now().Unix()); err != nil {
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

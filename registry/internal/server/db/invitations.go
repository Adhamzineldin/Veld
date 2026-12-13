package db

import (
	"database/sql"
	"errors"
	"time"

	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

// InvitationTTL is how long an invitation stays open.
const InvitationTTL = 14 * 24 * time.Hour

// Invitation audit actions.
const (
	ActionInviteCreate  = "invitation.create"
	ActionInviteCancel  = "invitation.cancel"
	ActionInviteDecline = "invitation.decline"
)

// Invitation errors, matched with errors.Is.
var (
	ErrAlreadyMember  = errors.New("user is already a member")
	ErrAlreadyInvited = errors.New("user already has a pending invitation")
	ErrNoInvitation   = errors.New("invitation not found")
	ErrInviteExpired  = errors.New("invitation expired")
	ErrInviteStale    = errors.New("invitation is no longer valid")
)

const invitationSelect = `
	SELECT i.id, o.name, o.display_name, u.username, i.role, b.username, i.created_at, i.expires_at
	FROM org_invitations i
	JOIN orgs o ON o.id = i.org_id
	JOIN users u ON u.id = i.invitee_id
	JOIN users b ON b.id = i.invited_by`

func scanInvitation(r rowScanner) (*models.Invitation, error) {
	v := &models.Invitation{}
	err := r.Scan(&v.ID, &v.Org, &v.OrgDisplayName, &v.Invitee, &v.Role, &v.InvitedBy, &v.CreatedAt, &v.ExpiresAt)
	return v, err
}

func (d *DB) purgeExpiredInvitations() error {
	_, err := d.conn.Exec(`DELETE FROM org_invitations WHERE expires_at <= now()`)
	return err
}

// CreateInvitation records an invitation of inviteeID to the org with role.
// check runs under the org lock with the inviter's role, the invited role
// and the owner count, like the rules of a membership change. An open invitation of
// the same person that has expired is replaced. The invitation is audited in
// the same transaction.
func (d *DB) CreateInvitation(id, orgID, actorID, inviteeID, role string, check InviteCheck, ev AuditEntry) (*models.Invitation, error) {
	var out *models.Invitation
	err := d.withLockedOrg(orgID, func(tx *sql.Tx) error {
		actorRole, err := roleOf(tx, orgID, actorID)
		if err != nil {
			return err
		}
		var owners int
		if err := tx.QueryRow(`SELECT COUNT(*) FROM org_members WHERE org_id=$1 AND role='owner'`, orgID).Scan(&owners); err != nil {
			return err
		}
		if err := check(actorRole, role, owners); err != nil {
			return err
		}
		if cur, err := roleOf(tx, orgID, inviteeID); err != nil {
			return err
		} else if cur != "" {
			return ErrAlreadyMember
		}
		if _, err := tx.Exec(`DELETE FROM org_invitations WHERE org_id=$1 AND invitee_id=$2 AND expires_at <= now()`, orgID, inviteeID); err != nil {
			return err
		}
		var open int
		if err := tx.QueryRow(`SELECT COUNT(*) FROM org_invitations WHERE org_id=$1 AND invitee_id=$2`, orgID, inviteeID).Scan(&open); err != nil {
			return err
		}
		if open > 0 {
			return ErrAlreadyInvited
		}
		if _, err := tx.Exec(`INSERT INTO org_invitations(id,org_id,invitee_id,role,invited_by,expires_at)
			VALUES($1,$2,$3,$4,$5, now() + $6 * interval '1 second')`,
			id, orgID, inviteeID, role, actorID, int64(InvitationTTL/time.Second)); err != nil {
			return err
		}
		if out, err = scanInvitation(tx.QueryRow(invitationSelect+` WHERE i.id=$1`, id)); err != nil {
			return err
		}
		ev.ActorID, ev.OrgID, ev.Action = actorID, orgID, ActionInviteCreate
		ev.Detail = map[string]any{"role": role, "invitation": id, "expires_at": out.ExpiresAt.UTC().Format(time.RFC3339)}
		return recordAudit(tx, ev)
	})
	return out, err
}

// ListOrgInvitations returns the org's open invitations, oldest first.
func (d *DB) ListOrgInvitations(orgID string) ([]*models.Invitation, error) {
	if err := d.purgeExpiredInvitations(); err != nil {
		return nil, err
	}
	return d.queryInvitations(invitationSelect+` WHERE i.org_id=$1 ORDER BY i.created_at, i.id`, orgID)
}

// ListUserInvitations returns the open invitations addressed to userID.
func (d *DB) ListUserInvitations(userID string) ([]*models.Invitation, error) {
	if err := d.purgeExpiredInvitations(); err != nil {
		return nil, err
	}
	return d.queryInvitations(invitationSelect+` WHERE i.invitee_id=$1 ORDER BY i.created_at, i.id`, userID)
}

func (d *DB) queryInvitations(q string, arg string) ([]*models.Invitation, error) {
	rows, err := d.conn.Query(q, arg)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []*models.Invitation
	for rows.Next() {
		v, err := scanInvitation(rows)
		if err != nil {
			return nil, err
		}
		out = append(out, v)
	}
	return out, rows.Err()
}

// CancelInvitation deletes the org's open invitation id and audits it.
// ErrNoInvitation means there is none.
func (d *DB) CancelInvitation(orgID, id, actorID string, ev AuditEntry) error {
	return d.inTx(func(tx *sql.Tx) error {
		var invitee, role string
		err := tx.QueryRow(`DELETE FROM org_invitations i USING users u
			WHERE i.id=$1 AND i.org_id=$2 AND u.id=i.invitee_id AND i.expires_at > now()
			RETURNING u.username, i.role`, id, orgID).Scan(&invitee, &role)
		if errors.Is(err, sql.ErrNoRows) {
			return ErrNoInvitation
		}
		if err != nil {
			return err
		}
		ev.ActorID, ev.OrgID, ev.Action, ev.Target = actorID, orgID, ActionInviteCancel, invitee
		ev.Detail = map[string]any{"role": role, "invitation": id}
		return recordAudit(tx, ev)
	})
}

// DeclineInvitation deletes the invitation addressed to userID and audits it.
func (d *DB) DeclineInvitation(id, userID string, ev AuditEntry) error {
	return d.inTx(func(tx *sql.Tx) error {
		var orgID, role string
		err := tx.QueryRow(`DELETE FROM org_invitations WHERE id=$1 AND invitee_id=$2
			RETURNING org_id, role`, id, userID).Scan(&orgID, &role)
		if errors.Is(err, sql.ErrNoRows) {
			return ErrNoInvitation
		}
		if err != nil {
			return err
		}
		ev.ActorID, ev.OrgID, ev.Action = userID, orgID, ActionInviteDecline
		ev.Detail = map[string]any{"role": role, "invitation": id}
		return recordAudit(tx, ev)
	})
}

// AcceptInvitation makes userID a member with the invited role and deletes the
// invitation, in one transaction under the org lock, with a "member.add" audit
// row. check judges the invitation again with the inviter's role as it is now
// (a demoted inviter cannot have granted the role): when it refuses, the
// invitation is deleted and ErrInviteStale returned. An expired invitation is
// deleted and ErrInviteExpired returned. It returns the org name and role.
func (d *DB) AcceptInvitation(id, userID string, check InviteCheck, ev AuditEntry) (org, role string, err error) {
	var orgID string
	err = d.conn.QueryRow(`SELECT org_id FROM org_invitations WHERE id=$1 AND invitee_id=$2`, id, userID).Scan(&orgID)
	if errors.Is(err, sql.ErrNoRows) {
		return "", "", ErrNoInvitation
	}
	if err != nil {
		return "", "", err
	}
	var outcome error
	err = d.withLockedOrg(orgID, func(tx *sql.Tx) error {
		outcome = nil
		var inviter string
		var expired bool
		var orgName string
		err := tx.QueryRow(`SELECT i.invited_by, i.role, i.expires_at <= now(), o.name
			FROM org_invitations i JOIN orgs o ON o.id=i.org_id
			WHERE i.id=$1 AND i.invitee_id=$2`, id, userID).Scan(&inviter, &role, &expired, &orgName)
		if errors.Is(err, sql.ErrNoRows) {
			outcome = ErrNoInvitation
			return nil
		}
		if err != nil {
			return err
		}
		org = orgName
		if _, err := tx.Exec(`DELETE FROM org_invitations WHERE id=$1`, id); err != nil {
			return err
		}
		if expired {
			outcome = ErrInviteExpired
			return nil
		}
		if e := acceptable(tx, orgID, inviter, userID, role, check); e != nil {
			if errors.Is(e, ErrAlreadyMember) || errors.Is(e, ErrInviteStale) {
				outcome = e
				return nil
			}
			return e
		}
		if err := writeMemberRole(tx, orgID, userID, role); err != nil {
			return err
		}
		ev.Detail = map[string]any{"role": role, "previous_role": "", "invitation": id, "via": "invitation"}
		ev.ActorID, ev.OrgID, ev.Action = inviter, orgID, ActionMemberAdd
		return recordAudit(tx, ev)
	})
	if err == nil {
		err = outcome
	}
	return org, role, err
}

// acceptable reports why an invitation can no longer be accepted, nil if it can.
func acceptable(tx *sql.Tx, orgID, inviter, userID, role string, check InviteCheck) error {
	cur, err := roleOf(tx, orgID, userID)
	if err != nil {
		return err
	}
	if cur != "" {
		return ErrAlreadyMember
	}
	inviterRole, err := roleOf(tx, orgID, inviter)
	if err != nil {
		return err
	}
	var owners int
	if err := tx.QueryRow(`SELECT COUNT(*) FROM org_members WHERE org_id=$1 AND role='owner'`, orgID).Scan(&owners); err != nil {
		return err
	}
	if check(inviterRole, role, owners) != nil {
		return ErrInviteStale
	}
	return nil
}

// InviteCheck decides whether an inviter in inviterRole may offer role, given
// the number of owners. A non-nil error refuses the invitation.
type InviteCheck func(inviterRole, role string, owners int) error

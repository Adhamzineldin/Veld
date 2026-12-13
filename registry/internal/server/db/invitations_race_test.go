package db

import (
	"errors"
	"testing"
	"time"

	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

// A cancel that commits between accept's read and accept's delete must win:
// the invitee must not become a member.
func TestAcceptInvitationLosesToConcurrentCancel(t *testing.T) {
	d := openAuditDB(t)
	now := time.Now()
	for _, u := range []*models.User{
		{ID: "u-own", Email: "own@x.io", Username: "own", PasswordHash: "x", CreatedAt: now},
		{ID: "u-inv", Email: "inv@x.io", Username: "inv", PasswordHash: "x", CreatedAt: now},
	} {
		if err := d.CreateUser(u); err != nil {
			t.Fatal(err)
		}
	}
	org := &models.Org{ID: "o1", Name: "acme", CreatedAt: now}
	if err := d.CreateOrgWithOwner(org, "u-own", AuditEntry{}); err != nil {
		t.Fatal(err)
	}
	allow := func(string, string, int) error { return nil }
	if _, err := d.CreateInvitation("i1", "o1", "u-own", "u-inv", "admin", allow); err != nil {
		t.Fatal(err)
	}

	// The cancel deletes the row but has not committed yet.
	tx, err := d.conn.Begin()
	if err != nil {
		t.Fatal(err)
	}
	if _, err := tx.Exec(`DELETE FROM org_invitations WHERE id='i1'`); err != nil {
		t.Fatal(err)
	}
	done := make(chan error, 1)
	go func() {
		_, _, err := d.AcceptInvitation("i1", "u-inv", allow, AuditEntry{})
		done <- err
	}()
	time.Sleep(700 * time.Millisecond) // accept has read the row and waits on the delete
	if err := tx.Commit(); err != nil {
		t.Fatal(err)
	}
	if err := <-done; !errors.Is(err, ErrNoInvitation) {
		t.Fatalf("accept error = %v, want ErrNoInvitation", err)
	}
	var n int
	if err := d.conn.QueryRow(`SELECT count(*) FROM org_members WHERE user_id='u-inv'`).Scan(&n); err != nil {
		t.Fatal(err)
	}
	if n != 0 {
		t.Fatalf("invitee became a member after the cancel")
	}
}

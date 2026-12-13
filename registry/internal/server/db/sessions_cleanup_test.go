package db

import (
	"testing"
	"time"
)

func seedSessions(t *testing.T, d *DB) {
	t.Helper()
	c := d.conn
	if _, err := c.Exec(`INSERT INTO users(id,email,username,password_hash) VALUES('su','su@example.com','su','x')`); err != nil {
		t.Fatal(err)
	}
	rows := []string{
		`('expired-old','su',NOW()-interval '20 days',NOW()-interval '10 days',NULL)`,
		`('revoked-old','su',NOW()-interval '20 days',NOW()+interval '3 days',NOW()-interval '10 days')`,
		`('expired-recent','su',NOW()-interval '3 days',NOW()-interval '1 day',NULL)`,
		`('revoked-recent','su',NOW()-interval '3 days',NOW()+interval '3 days',NOW()-interval '1 day')`,
		`('live','su',NOW(),NOW()+interval '3 days',NULL)`,
	}
	for _, r := range rows {
		if _, err := c.Exec(`INSERT INTO sessions(id,user_id,created_at,expires_at,revoked_at) VALUES ` + r); err != nil {
			t.Fatal(err)
		}
	}
}

func sessionIDs(t *testing.T, d *DB) map[string]bool {
	t.Helper()
	rows, err := d.conn.Query(`SELECT id FROM sessions`)
	if err != nil {
		t.Fatal(err)
	}
	defer rows.Close()
	got := map[string]bool{}
	for rows.Next() {
		var id string
		if err := rows.Scan(&id); err != nil {
			t.Fatal(err)
		}
		got[id] = true
	}
	return got
}

// Sessions that ended (expired or revoked) more than the grace period ago are
// deleted; recent and live ones stay.
func TestDeleteStaleSessionsKeepsRecentAndLiveOnes(t *testing.T) {
	d, err := openEmbedded(migrateTestDSN(t))
	if err != nil {
		t.Fatal(err)
	}
	defer d.Close()
	seedSessions(t, d)
	n, err := d.DeleteStaleSessions(time.Now().Add(-SessionGrace))
	if err != nil || n != 2 {
		t.Fatalf("DeleteStaleSessions = %d, %v; want 2", n, err)
	}
	got := sessionIDs(t, d)
	for _, id := range []string{"expired-recent", "revoked-recent", "live"} {
		if !got[id] {
			t.Errorf("session %s was deleted", id)
		}
	}
	if got["expired-old"] || got["revoked-old"] {
		t.Errorf("stale sessions remain: %v", got)
	}
}

// Creating a session sweeps stale ones, at most once an hour.
func TestCreateSessionSweepsStaleSessionsOncePerHour(t *testing.T) {
	d, err := openEmbedded(migrateTestDSN(t))
	if err != nil {
		t.Fatal(err)
	}
	defer d.Close()
	seedSessions(t, d)
	exp := time.Now().Add(time.Hour)
	if err := d.CreateSession("new1", "su", exp); err != nil {
		t.Fatal(err)
	}
	if got := sessionIDs(t, d); got["expired-old"] || got["revoked-old"] || !got["new1"] || !got["live"] {
		t.Fatalf("after the first CreateSession: %v", got)
	}
	if _, err := d.conn.Exec(`INSERT INTO sessions(id,user_id,expires_at) VALUES('expired-again','su',NOW()-interval '30 days')`); err != nil {
		t.Fatal(err)
	}
	if err := d.CreateSession("new2", "su", exp); err != nil {
		t.Fatal(err)
	}
	if !sessionIDs(t, d)["expired-again"] {
		t.Fatal("a second sweep ran within the hour")
	}
}

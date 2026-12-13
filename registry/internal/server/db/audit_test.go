package db

import (
	"database/sql"
	"errors"
	"testing"
)

// openAuditDB opens a fresh migrated database for one test.
func openAuditDB(t *testing.T) *DB {
	t.Helper()
	d, err := openEmbedded(migrateTestDSN(t))
	if err != nil {
		t.Fatalf("open: %v", err)
	}
	t.Cleanup(func() { _ = d.Close() })
	return d
}

func countAudit(t *testing.T, d *DB) int {
	t.Helper()
	var n int
	if err := d.conn.QueryRow(`SELECT count(*) FROM audit_events`).Scan(&n); err != nil {
		t.Fatal(err)
	}
	return n
}

func TestRecordAuditStoresOneRow(t *testing.T) {
	d := openAuditDB(t)
	e := AuditEntry{ActorID: "u1", OrgID: "o1", Action: ActionTokenCreate, Target: "t1", IP: "10.0.0.1",
		Detail: map[string]any{"name": "ci", "scopes": []string{"write"}}}
	if err := recordAudit(d.conn, e); err != nil {
		t.Fatalf("record: %v", err)
	}
	var actor, org, action, target, ip, detail string
	if err := d.conn.QueryRow(`SELECT actor_id, org_id, action, target, ip, detail::text FROM audit_events`).
		Scan(&actor, &org, &action, &target, &ip, &detail); err != nil {
		t.Fatal(err)
	}
	if actor != "u1" || org != "o1" || action != ActionTokenCreate || target != "t1" || ip != "10.0.0.1" {
		t.Fatalf("row = %s %s %s %s %s", actor, org, action, target, ip)
	}
	if detail != `{"name": "ci", "scopes": ["write"]}` {
		t.Fatalf("detail = %s", detail)
	}
}

func TestRecordAuditAccountEventHasNullOrg(t *testing.T) {
	d := openAuditDB(t)
	if err := recordAudit(d.conn, AuditEntry{ActorID: "u1", Action: ActionTOTPEnable}); err != nil {
		t.Fatal(err)
	}
	var null bool
	if err := d.conn.QueryRow(`SELECT org_id IS NULL FROM audit_events`).Scan(&null); err != nil {
		t.Fatal(err)
	}
	if !null {
		t.Fatal("account-level event stored an org id")
	}
}

func TestInTxRollsBackAuditWithTheChange(t *testing.T) {
	d := openAuditDB(t)
	boom := errors.New("boom")
	err := d.inTx(func(tx *sql.Tx) error {
		if err := recordAudit(tx, AuditEntry{Action: ActionOrgCreate}); err != nil {
			return err
		}
		return boom
	})
	if !errors.Is(err, boom) {
		t.Fatalf("err = %v, want boom", err)
	}
	if n := countAudit(t, d); n != 0 {
		t.Fatalf("%d audit rows after rollback, want 0", n)
	}
}

func TestListAuditEventsPagesNewestFirst(t *testing.T) {
	d := openAuditDB(t)
	for i := 0; i < 5; i++ {
		if err := recordAudit(d.conn, AuditEntry{OrgID: "o1", Action: ActionPackagePublish, Target: string(rune('a' + i))}); err != nil {
			t.Fatal(err)
		}
	}
	if err := recordAudit(d.conn, AuditEntry{OrgID: "other", Action: ActionPackagePublish}); err != nil {
		t.Fatal(err)
	}
	first, err := d.ListAuditEvents("o1", 0, 2)
	if err != nil || len(first) != 2 || first[0].Target != "e" || first[1].Target != "d" {
		t.Fatalf("first page = %v, %v", first, err)
	}
	second, err := d.ListAuditEvents("o1", first[1].ID, 2)
	if err != nil || len(second) != 2 || second[0].Target != "c" || second[1].Target != "b" {
		t.Fatalf("second page = %v, %v", second, err)
	}
	rest, err := d.ListAuditEvents("o1", second[1].ID, 200)
	if err != nil || len(rest) != 1 || rest[0].Target != "a" {
		t.Fatalf("last page = %v, %v", rest, err)
	}
	if _, err := d.ListAuditEvents("o1", 0, 0); err == nil {
		t.Fatal("limit 0 accepted")
	}
	if _, err := d.ListAuditEvents("o1", 0, 201); err == nil {
		t.Fatal("limit 201 accepted")
	}
}

package server_test

import (
	"fmt"
	"net/http"
	"sync"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// failAuditOfTarget makes the publish audit row of one target fail, so one
// publish can be made to fail while others run normally.
func failAuditOfTarget(t *testing.T, e *servertest.Env, target string) {
	t.Helper()
	stmts := []string{
		`CREATE FUNCTION refuse_audit_target() RETURNS trigger AS $$ BEGIN RAISE EXCEPTION 'audit refused'; END $$ LANGUAGE plpgsql`,
		fmt.Sprintf(`CREATE TRIGGER refuse_audit_target BEFORE INSERT ON audit_events FOR EACH ROW WHEN (NEW.target = '%s') EXECUTE FUNCTION refuse_audit_target()`, target),
	}
	for _, s := range stmts {
		if _, err := e.DB().Exec(s); err != nil {
			t.Fatalf("%s: %v", s, err)
		}
	}
}

// A first publish that fails after the package row would have been made must
// leave no empty package, and the same publish works once the cause is gone.
func TestFailedFirstPublishLeavesNoEmptyPackage(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	failAuditOf(t, e, "package.publish")

	data := servertest.Tarball(t, "acme", "lib", "1.0.0", "model A { id: string }\n")
	r, err := e.Publish(owner, "acme", "lib", "1.0.0", data)
	mustStatus(t, r, err, http.StatusInternalServerError, "first publish with a failing audit")
	if n := count(t, e, `SELECT count(*) FROM packages`); n != 0 {
		t.Fatalf("%d package rows after a failed first publish, want 0", n)
	}
	if _, err := e.DB().Exec(`DROP TRIGGER refuse_audit ON audit_events`); err != nil {
		t.Fatal(err)
	}
	r, err = e.Publish(owner, "acme", "lib", "1.0.0", data)
	mustStatus(t, r, err, http.StatusCreated, "retry")
	if n := count(t, e, `SELECT count(*) FROM packages WHERE name = 'lib'`); n != 1 {
		t.Fatalf("%d package rows after the retry, want 1", n)
	}
}

// A failed publish of a later version never removes a package that has versions.
func TestFailedLaterPublishKeepsThePackage(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	d1 := servertest.Tarball(t, "acme", "lib", "1.0.0", "model A { id: string }\n")
	r, err := e.Publish(owner, "acme", "lib", "1.0.0", d1)
	mustStatus(t, r, err, http.StatusCreated, "first publish")
	failAuditOfTarget(t, e, "@acme/lib@1.1.0")

	d2 := servertest.Tarball(t, "acme", "lib", "1.1.0", "model A { id: string }\n")
	r, err = e.Publish(owner, "acme", "lib", "1.1.0", d2)
	mustStatus(t, r, err, http.StatusInternalServerError, "failing second publish")
	if n := count(t, e, `SELECT count(*) FROM packages WHERE name = 'lib'`); n != 1 {
		t.Fatalf("%d package rows, want 1", n)
	}
	if n := count(t, e, `SELECT count(*) FROM package_versions`); n != 1 {
		t.Fatalf("%d versions, want 1", n)
	}
}

// Several first publishes of one new package run at once while one of them
// fails: the others all succeed and the package keeps exactly their versions.
func TestConcurrentFirstPublishesWithOneFailure(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	failAuditOfTarget(t, e, "@acme/lib@1.0.0")

	versions := []string{"1.0.0", "1.0.1", "1.0.2", "1.0.3", "1.0.4"}
	status := make([]int, len(versions))
	var wg sync.WaitGroup
	for i, v := range versions {
		wg.Add(1)
		go func() {
			defer wg.Done()
			data := servertest.Tarball(t, "acme", "lib", v, "model A { id: string }\n")
			r, err := e.Publish(owner, "acme", "lib", v, data)
			if err != nil {
				return
			}
			status[i] = r.Status
		}()
	}
	wg.Wait()
	for i, v := range versions {
		want := http.StatusCreated
		if v == "1.0.0" {
			want = http.StatusInternalServerError
		}
		if status[i] != want {
			t.Errorf("publish %s: status %d, want %d", v, status[i], want)
		}
	}
	if n := count(t, e, `SELECT count(*) FROM packages WHERE name = 'lib'`); n != 1 {
		t.Fatalf("%d package rows, want 1", n)
	}
	if n := count(t, e, `SELECT count(*) FROM package_versions`); n != len(versions)-1 {
		t.Fatalf("%d versions, want %d", n, len(versions)-1)
	}
}

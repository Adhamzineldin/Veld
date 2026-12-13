package server_test

import (
	"encoding/json"
	"fmt"
	"net/http"
	"strings"
	"sync"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// Two owners remove each other at the same moment, 20 times over. The
// last-owner rule must hold every time: exactly one removal succeeds, and
// the organization keeps one owner.
func TestLastOwnerRaceKeepsAnOwner(t *testing.T) {
	e := servertest.New(t)
	alice := e.Register("alice@example.com", "alice", "correct horse battery")
	bob := e.Register("bob@example.com", "bob", "correct horse battery")

	const rounds = 20
	for i := 0; i < rounds; i++ {
		org := fmt.Sprintf("race-%d", i)
		e.CreateOrg(alice, org)
		e.AddMember(alice, org, "bob", "owner")

		statuses := make([]int, 2)
		var wg sync.WaitGroup
		for j, c := range []struct {
			caller servertest.Session
			target string
		}{{alice, "bob"}, {bob, "alice"}} {
			wg.Add(1)
			go func(j int, caller servertest.Session, target string) {
				defer wg.Done()
				r, err := e.Do(http.MethodDelete, "/api/v1/orgs/"+org+"/members/"+target, caller.Token, nil)
				if err != nil {
					statuses[j] = -1
					return
				}
				statuses[j] = r.Status
			}(j, c.caller, c.target)
		}
		wg.Wait()

		var owners int
		if err := e.DB().QueryRow(`SELECT count(*) FROM org_members m JOIN orgs o ON o.id=m.org_id
			WHERE o.name=$1 AND m.role='owner'`, org).Scan(&owners); err != nil {
			t.Fatal(err)
		}
		if owners != 1 {
			t.Fatalf("round %d: %d owners left, want 1 (statuses %v)", i, owners, statuses)
		}
		removed := 0
		for _, s := range statuses {
			switch s {
			case http.StatusNoContent:
				removed++
			case http.StatusForbidden, http.StatusConflict, http.StatusBadRequest, http.StatusNotFound:
			default:
				t.Fatalf("round %d: unexpected status %d (statuses %v)", i, s, statuses)
			}
		}
		if removed != 1 {
			t.Fatalf("round %d: %d removals succeeded, want exactly 1 (statuses %v)", i, removed, statuses)
		}
	}
}

// The organization page shows member emails only to members of that org.
func TestMemberEmailsAreHiddenFromNonMembers(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.Register("stranger@example.com", "stranger", "correct horse battery")
	stranger := e.Login("stranger@example.com", "correct horse battery")
	e.CreateOrg(owner, "acme")

	emailsSeen := func(token string) []string {
		t.Helper()
		r, err := e.Do(http.MethodGet, "/api/v1/orgs/acme", token, nil)
		if err != nil || r.Status != http.StatusOK {
			t.Fatalf("org page: status %d, err %v", r.Status, err)
		}
		var page struct {
			Members []struct {
				Email string `json:"email"`
			} `json:"members"`
		}
		r.JSON(t, &page)
		var emails []string
		for _, m := range page.Members {
			if m.Email != "" {
				emails = append(emails, m.Email)
			}
		}
		return emails
	}

	if got := emailsSeen(""); len(got) != 0 {
		t.Fatalf("anonymous viewer sees member emails: %v", got)
	}
	if got := emailsSeen(stranger.Token); len(got) != 0 {
		t.Fatalf("non-member sees member emails: %v", got)
	}
	if got := emailsSeen(owner.Token); len(got) != 1 || got[0] != "owner@example.com" {
		t.Fatalf("member does not see her own org's emails: %v", got)
	}
}

// A private package is invisible to anyone outside the organization: 404 on
// its pages, and absent from the lists, search and the organization page.
// Members still see it.
func TestPrivatePackageIsVisibleOnlyToMembers(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	outsider := e.Register("outsider@example.com", "outsider", "correct horse battery")
	e.CreateOrg(owner, "acme")
	e.PublishOK(owner, "acme", "secret", "1.0.0")
	e.PublishOK(owner, "acme", "open", "1.0.0")
	e.SetVisibility("acme", "secret", "private")

	paths := []string{
		"/api/v1/packages/acme/secret",
		"/api/v1/packages/acme/secret/versions",
		"/api/v1/packages/acme/secret/1.0.0/download",
	}
	for _, token := range []string{"", outsider.Token} {
		for _, p := range paths {
			r, err := e.Do(http.MethodGet, p, token, nil)
			if err != nil || r.Status != http.StatusNotFound {
				t.Fatalf("GET %s as outsider: status %d, err %v, want 404", p, r.Status, err)
			}
		}
		if names := packageNames(t, e, "/api/v1/packages", token); contains(names, "secret") {
			t.Fatalf("private package listed to an outsider: %v", names)
		}
		if names := packageNames(t, e, "/api/v1/packages?q=secret", token); contains(names, "secret") {
			t.Fatalf("private package found by search: %v", names)
		}
		if names := packageNames(t, e, "/api/v1/orgs/acme", token); contains(names, "secret") {
			t.Fatalf("private package on the org page: %v", names)
		}
	}

	for _, p := range paths {
		r, err := e.Do(http.MethodGet, p, owner.Token, nil)
		if err != nil || r.Status != http.StatusOK {
			t.Fatalf("GET %s as a member: status %d, err %v, want 200", p, r.Status, err)
		}
	}
	if names := packageNames(t, e, "/api/v1/packages", owner.Token); !contains(names, "secret") {
		t.Fatalf("member does not see the private package in the list: %v", names)
	}
	if names := packageNames(t, e, "/api/v1/orgs/acme", owner.Token); !contains(names, "secret") {
		t.Fatalf("member does not see the private package on the org page: %v", names)
	}
	if names := packageNames(t, e, "/api/v1/packages", ""); !contains(names, "open") {
		t.Fatalf("public package missing from the anonymous list: %v", names)
	}
}

// packageNames returns the package names in a listing: a JSON array of
// packages, or an object whose "packages" field is one.
func packageNames(t *testing.T, e *servertest.Env, path, token string) []string {
	t.Helper()
	r, err := e.Do(http.MethodGet, path, token, nil)
	if err != nil || r.Status != http.StatusOK {
		t.Fatalf("GET %s: status %d, err %v", path, r.Status, err)
	}
	var list []struct {
		Name string `json:"name"`
	}
	if strings.HasPrefix(string(r.Body), "[") {
		if err := json.Unmarshal(r.Body, &list); err != nil {
			t.Fatal(err)
		}
	} else {
		var page struct {
			Packages []struct {
				Name string `json:"name"`
			} `json:"packages"`
		}
		r.JSON(t, &page)
		for _, p := range page.Packages {
			list = append(list, p)
		}
	}
	names := make([]string, 0, len(list))
	for _, p := range list {
		names = append(names, p.Name)
	}
	return names
}

func contains(names []string, want string) bool {
	for _, n := range names {
		if n == want {
			return true
		}
	}
	return false
}

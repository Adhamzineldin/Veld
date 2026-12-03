package auth

import (
	"errors"
	"testing"
	"time"

	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

func TestLimitToParent(t *testing.T) {
	now := time.Date(2027, 1, 1, 0, 0, 0, 0, time.UTC)
	later := now.Add(48 * time.Hour)
	earlier := now.Add(-48 * time.Hour)
	admin := &models.Token{ID: "p", Scopes: []string{"admin"}}
	bound := &models.Token{ID: "p", Scopes: []string{"admin"}, OrgID: "org-a"}
	expiring := &models.Token{ID: "p", Scopes: []string{"admin"}, ExpiresAt: &now}
	readWrite := &models.Token{ID: "p", Scopes: []string{"read", "write"}}

	cases := []struct {
		name      string
		parent    *models.Token
		req       TokenGrant
		wantErr   bool
		wantOrg   string
		wantExpAt *time.Time
	}{
		{"session asks for anything", nil, TokenGrant{Scopes: []Scope{ScopeAdmin}, OrgID: "org-b"}, false, "org-b", nil},
		{"admin parent grants any scope", admin, TokenGrant{Scopes: []Scope{ScopeRead, ScopeWrite, ScopeDelete, ScopeAdmin}}, false, "", nil},
		{"scope the parent lacks is refused", readWrite, TokenGrant{Scopes: []Scope{ScopeDelete}}, true, "", nil},
		{"scope the parent holds is allowed", readWrite, TokenGrant{Scopes: []Scope{ScopeWrite}}, false, "", nil},
		{"bound parent binds an unbound request", bound, TokenGrant{Scopes: []Scope{ScopeRead}}, false, "org-a", nil},
		{"bound parent allows its own org", bound, TokenGrant{Scopes: []Scope{ScopeRead}, OrgID: "org-a"}, false, "org-a", nil},
		{"bound parent refuses another org", bound, TokenGrant{Scopes: []Scope{ScopeRead}, OrgID: "org-b"}, true, "", nil},
		{"expiring parent caps a never-expiring request", expiring, TokenGrant{Scopes: []Scope{ScopeRead}}, false, "", &now},
		{"expiring parent allows an earlier expiry", expiring, TokenGrant{Scopes: []Scope{ScopeRead}, ExpiresAt: &earlier}, false, "", &earlier},
		{"expiring parent refuses a later expiry", expiring, TokenGrant{Scopes: []Scope{ScopeRead}, ExpiresAt: &later}, true, "", nil},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			got, err := LimitToParent(c.parent, c.req)
			if c.wantErr {
				if !errors.Is(err, ErrExceedsParent) {
					t.Fatalf("err = %v, want ErrExceedsParent", err)
				}
				return
			}
			if err != nil {
				t.Fatalf("unexpected error: %v", err)
			}
			if got.OrgID != c.wantOrg {
				t.Errorf("org = %q, want %q", got.OrgID, c.wantOrg)
			}
			switch {
			case c.wantExpAt == nil && got.ExpiresAt != nil:
				t.Errorf("expires = %v, want never", got.ExpiresAt)
			case c.wantExpAt != nil && (got.ExpiresAt == nil || !got.ExpiresAt.Equal(*c.wantExpAt)):
				t.Errorf("expires = %v, want %v", got.ExpiresAt, c.wantExpAt)
			}
		})
	}
}

// The capped expiry must be a copy: changing it must not move the parent's.
func TestLimitToParentCopiesTheExpiry(t *testing.T) {
	exp := time.Date(2027, 1, 1, 0, 0, 0, 0, time.UTC)
	parent := &models.Token{Scopes: []string{"admin"}, ExpiresAt: &exp}
	got, err := LimitToParent(parent, TokenGrant{Scopes: []Scope{ScopeRead}})
	if err != nil {
		t.Fatal(err)
	}
	*got.ExpiresAt = got.ExpiresAt.Add(time.Hour)
	if !parent.ExpiresAt.Equal(exp) {
		t.Fatal("the child's expiry aliases the parent's")
	}
}

package handlers

import (
	"context"
	"errors"
	"net/http"
	"net/http/httptest"
	"testing"

	serverauth "github.com/Adhamzineldin/Veld/registry/internal/server/auth"
	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

// fakeMembers answers GetOrgMember from a set of "org/user" pairs and counts calls.
type fakeMembers struct {
	pairs map[string]bool
	err   error
	calls int
}

func (f *fakeMembers) GetOrgMember(orgID, userID string) (*models.OrgMember, error) {
	f.calls++
	if f.err != nil {
		return nil, f.err
	}
	if f.pairs[orgID+"/"+userID] {
		return &models.OrgMember{}, nil
	}
	return nil, nil
}

func viewerRequest(user *models.User, tok *models.Token) *http.Request {
	r := httptest.NewRequest(http.MethodGet, "/api/v1/packages/acme/lib", nil)
	ctx := r.Context()
	if user != nil {
		ctx = context.WithValue(ctx, serverauth.ContextUser, user)
	}
	if tok != nil {
		ctx = context.WithValue(ctx, serverauth.ContextToken, tok)
	}
	return r.WithContext(ctx)
}

func TestCanSee(t *testing.T) {
	member := &models.User{ID: "member"}
	stranger := &models.User{ID: "stranger"}
	public := &models.Package{Visibility: "public"}
	private := &models.Package{Visibility: "private"}
	cases := []struct {
		name      string
		pkg       *models.Package
		user      *models.User
		tok       *models.Token
		lookupErr error
		want      bool
		wantCalls int
	}{
		{"public, anonymous", public, nil, nil, nil, true, 0},
		{"public, stranger", public, stranger, nil, nil, true, 0},
		{"private, anonymous", private, nil, nil, nil, false, 0},
		{"private, stranger", private, stranger, nil, nil, false, 1},
		{"private, member session", private, member, nil, nil, true, 1},
		{"private, member token unbound", private, member, &models.Token{}, nil, true, 1},
		{"private, member token bound to this org", private, member, &models.Token{OrgID: "acme-id"}, nil, true, 1},
		{"private, member token bound to another org", private, member, &models.Token{OrgID: "other-id"}, nil, false, 0},
		{"private, lookup fails", private, member, nil, errors.New("db down"), false, 1},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			f := &fakeMembers{pairs: map[string]bool{"acme-id/member": true}, err: c.lookupErr}
			if got := canSee(viewerRequest(c.user, c.tok), f, "acme-id", c.pkg); got != c.want {
				t.Fatalf("canSee = %v, want %v", got, c.want)
			}
			if f.calls != c.wantCalls {
				t.Fatalf("membership lookups = %d, want %d", f.calls, c.wantCalls)
			}
		})
	}
}

func TestPackageViewer(t *testing.T) {
	cases := []struct {
		name              string
		user              *models.User
		tok               *models.Token
		wantUser, wantOrg string
	}{
		{"anonymous", nil, nil, "", ""},
		{"session", &models.User{ID: "u"}, nil, "u", ""},
		{"unbound token", &models.User{ID: "u"}, &models.Token{}, "u", ""},
		{"bound token", &models.User{ID: "u"}, &models.Token{OrgID: "o"}, "u", "o"},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			u, o := packageViewer(viewerRequest(c.user, c.tok))
			if u != c.wantUser || o != c.wantOrg {
				t.Fatalf("viewer = (%q, %q), want (%q, %q)", u, o, c.wantUser, c.wantOrg)
			}
		})
	}
}

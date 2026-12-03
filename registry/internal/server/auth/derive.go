package auth

import (
	"errors"
	"fmt"
	"time"

	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

// ErrExceedsParent means an API token asked for a token stronger than itself.
var ErrExceedsParent = errors.New("a token cannot create a token stronger than itself")

// TokenGrant is what a new API token may do: its scopes, the one
// organization it is bound to ("" = any), and when it expires (nil = never).
type TokenGrant struct {
	Scopes    []Scope
	OrgID     string
	ExpiresAt *time.Time
}

// LimitToParent checks a requested grant against the credential that asks
// for it. A session (parent == nil) may ask for anything its user may do, so
// the grant is returned unchanged. An API token may only create a token no
// stronger than itself:
//   - every requested scope must be one the parent holds;
//   - a parent bound to an organization binds the child to the same one;
//   - a parent that expires caps the child's expiry: a child asking for no
//     expiry gets the parent's, a child asking for a later one is refused.
//
// The child is also deleted with its parent (tokens.parent_token_id), so
// revoking a stolen token revokes everything it created.
func LimitToParent(parent *models.Token, req TokenGrant) (TokenGrant, error) {
	if parent == nil {
		return req, nil
	}
	for _, s := range req.Scopes {
		if !grants(parent.Scopes, s) {
			return TokenGrant{}, fmt.Errorf("%w: scope %q", ErrExceedsParent, s)
		}
	}
	if parent.OrgID != "" {
		if req.OrgID != "" && req.OrgID != parent.OrgID {
			return TokenGrant{}, fmt.Errorf("%w: another organization", ErrExceedsParent)
		}
		req.OrgID = parent.OrgID
	}
	if parent.ExpiresAt != nil {
		if req.ExpiresAt != nil && req.ExpiresAt.After(*parent.ExpiresAt) {
			return TokenGrant{}, fmt.Errorf("%w: expires after it", ErrExceedsParent)
		}
		if req.ExpiresAt == nil {
			exp := *parent.ExpiresAt
			req.ExpiresAt = &exp
		}
	}
	return req, nil
}

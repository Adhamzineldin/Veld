package auth

import (
	"errors"
	"fmt"
)

// Scope is a permission carried by an API token. Interactive sessions hold
// every scope; API tokens hold only the scopes they were created with.
type Scope string

const (
	ScopeRead   Scope = "read"
	ScopeWrite  Scope = "write"
	ScopeDelete Scope = "delete"
	ScopeAdmin  Scope = "admin" // implies every other scope
)

// DefaultTokenScopes is used when a token is created without scopes.
var DefaultTokenScopes = []Scope{ScopeRead}

var knownScopes = map[Scope]bool{ScopeRead: true, ScopeWrite: true, ScopeDelete: true, ScopeAdmin: true}

// ErrUnknownScope means a requested scope does not exist.
var ErrUnknownScope = errors.New("unknown scope")

// ParseScopes validates requested scope names. An empty request yields
// DefaultTokenScopes.
func ParseScopes(names []string) ([]Scope, error) {
	if len(names) == 0 {
		return append([]Scope(nil), DefaultTokenScopes...), nil
	}
	scopes := make([]Scope, 0, len(names))
	seen := make(map[Scope]bool, len(names))
	for _, n := range names {
		s := Scope(n)
		if !knownScopes[s] {
			return nil, fmt.Errorf("%w: %q", ErrUnknownScope, n)
		}
		if !seen[s] {
			seen[s] = true
			scopes = append(scopes, s)
		}
	}
	return scopes, nil
}

// grants reports whether a token holding held may act with required.
func grants(held []string, required Scope) bool {
	for _, h := range held {
		if Scope(h) == required || Scope(h) == ScopeAdmin {
			return true
		}
	}
	return false
}

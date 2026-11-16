package auth

import (
	"context"
	"errors"
	"net/http"
	"strings"
	"time"

	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

type contextKey string

const (
	ContextUser  contextKey = "user"
	ContextToken contextKey = "token"
)

// SessionCookie is the browser session cookie name.
const SessionCookie = "veld_session"

// Store is what authentication reads from the database.
type Store interface {
	GetUserByID(id string) (*models.User, error)
	GetTokenByHash(hash string) (*models.Token, error)
	TouchToken(id string)
}

// Requirement is what a route demands from its caller. Routes declare it in
// one table (server.registerRoutes), which makes that table the API's
// authorization matrix.
type Requirement struct {
	// Optional lets anonymous callers through; handlers then decide what an
	// anonymous caller may see. A presented but invalid credential is still
	// rejected.
	Optional bool
	// SessionOnly refuses API tokens: only an interactive login may call.
	SessionOnly bool
	// Scope is the scope an API token must hold ("" = any valid token).
	Scope Scope
}

// Authentication errors, matched with errors.Is.
var (
	ErrUnauthenticated   = errors.New("unauthenticated")
	ErrInsufficientScope = errors.New("token lacks the required scope")
	ErrSessionRequired   = errors.New("this action requires an interactive login, not an API token")
)

// Authenticator turns request credentials into a user and an optional token.
type Authenticator struct {
	store  Store
	secret string
	now    func() time.Time
}

// NewAuthenticator builds an Authenticator over store, verifying JWTs with secret.
func NewAuthenticator(store Store, secret string) *Authenticator {
	return &Authenticator{store: store, secret: secret, now: time.Now}
}

// Require returns middleware that enforces req before calling the handler.
func (a *Authenticator) Require(req Requirement) func(http.Handler) http.Handler {
	return func(next http.Handler) http.Handler {
		return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			user, tok, err := a.authenticate(r)
			if err == nil {
				err = authorize(req, user, tok)
			}
			if err != nil {
				writeAuthError(w, err)
				return
			}
			ctx := r.Context()
			if user != nil {
				ctx = context.WithValue(ctx, ContextUser, user)
			}
			if tok != nil {
				ctx = context.WithValue(ctx, ContextToken, tok)
				a.store.TouchToken(tok.ID)
			}
			next.ServeHTTP(w, r.WithContext(ctx))
		})
	}
}

// authorize checks an authenticated (or anonymous) caller against req.
func authorize(req Requirement, user *models.User, tok *models.Token) error {
	switch {
	case user == nil && req.Optional:
		return nil
	case user == nil:
		return ErrUnauthenticated
	case tok == nil: // interactive session: holds every scope
		return nil
	case req.SessionOnly:
		return ErrSessionRequired
	case req.Scope != "" && !grants(tok.Scopes, req.Scope):
		return ErrInsufficientScope
	}
	return nil
}

// authenticate resolves the request's credential. No credential gives
// (nil, nil, nil); an invalid credential is always an error, so a bad token
// is never silently treated as anonymous.
func (a *Authenticator) authenticate(r *http.Request) (*models.User, *models.Token, error) {
	if header := r.Header.Get("Authorization"); header != "" {
		credential, ok := strings.CutPrefix(header, "Bearer ")
		if !ok || credential == "" {
			return nil, nil, ErrUnauthenticated
		}
		if strings.HasPrefix(credential, tokenPrefix) {
			return a.fromAPIToken(credential)
		}
		user, err := a.fromSession(credential)
		return user, nil, err
	}
	if cookie, err := r.Cookie(SessionCookie); err == nil && cookie.Value != "" {
		user, err := a.fromSession(cookie.Value)
		return user, nil, err
	}
	return nil, nil, nil
}

func (a *Authenticator) fromSession(jwt string) (*models.User, error) {
	claims, err := VerifyJWT(jwt, a.secret, PurposeSession)
	if err != nil {
		return nil, errors.Join(ErrUnauthenticated, err)
	}
	return a.user(claims.Sub)
}

func (a *Authenticator) fromAPIToken(plain string) (*models.User, *models.Token, error) {
	tok, err := a.store.GetTokenByHash(HashToken(plain))
	if err != nil || tok == nil {
		return nil, nil, ErrUnauthenticated
	}
	if tok.ExpiresAt != nil && !a.now().Before(*tok.ExpiresAt) {
		return nil, nil, errors.Join(ErrUnauthenticated, ErrTokenExpired)
	}
	user, err := a.user(tok.UserID)
	if err != nil {
		return nil, nil, err
	}
	return user, tok, nil
}

func (a *Authenticator) user(id string) (*models.User, error) {
	u, err := a.store.GetUserByID(id)
	if err != nil || u == nil {
		return nil, ErrUnauthenticated
	}
	return u, nil
}

func writeAuthError(w http.ResponseWriter, err error) {
	status, msg := http.StatusUnauthorized, "unauthorized"
	switch {
	case errors.Is(err, ErrInsufficientScope):
		status, msg = http.StatusForbidden, ErrInsufficientScope.Error()
	case errors.Is(err, ErrSessionRequired):
		status, msg = http.StatusForbidden, ErrSessionRequired.Error()
	}
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_, _ = w.Write([]byte(`{"error":"` + msg + `"}`)) // the client has gone if this fails; nothing to recover
}

// GetUser extracts the authenticated user from context (nil when anonymous).
func GetUser(r *http.Request) *models.User {
	u, _ := r.Context().Value(ContextUser).(*models.User)
	return u
}

// GetToken extracts the API token from context (nil for sessions).
func GetToken(r *http.Request) *models.Token {
	t, _ := r.Context().Value(ContextToken).(*models.Token)
	return t
}

// TokenAllowsOrg reports whether the request's credential may act on orgID.
// Sessions and unbound tokens may; an org-bound token only on its own org.
func TokenAllowsOrg(r *http.Request, orgID string) bool {
	tok := GetToken(r)
	return tok == nil || tok.OrgID == "" || tok.OrgID == orgID
}

// TokenHasScope reports whether the request's credential holds scope.
// Sessions hold every scope; an API token only the scopes it was minted with.
// Handlers call it as a second check behind the route-level Requirement.
func TokenHasScope(r *http.Request, scope Scope) bool {
	tok := GetToken(r)
	return tok == nil || grants(tok.Scopes, scope)
}

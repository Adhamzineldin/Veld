// Package server wires up the Veld Registry HTTP server.
package server

import (
	"context"
	"errors"
	"fmt"
	"log"
	"log/slog"
	"net"
	"net/http"
	"os"
	"time"

	serverauth "github.com/Adhamzineldin/Veld/registry/internal/server/auth"
	"github.com/Adhamzineldin/Veld/registry/internal/server/blobs"
	"github.com/Adhamzineldin/Veld/registry/internal/server/clientip"
	"github.com/Adhamzineldin/Veld/registry/internal/server/db"
	"github.com/Adhamzineldin/Veld/registry/internal/server/email"
	"github.com/Adhamzineldin/Veld/registry/internal/server/handlers"
	"github.com/Adhamzineldin/Veld/registry/internal/server/ratelimit"
	"github.com/Adhamzineldin/Veld/registry/internal/server/secretbox"
	"github.com/Adhamzineldin/Veld/registry/internal/server/storage"
)

// Config holds runtime configuration for the registry server.
type Config struct {
	Addr               string       // e.g. ":8080"
	DSN                string       // PostgreSQL DSN: postgres://user:pass@host/db?sslmode=disable
	StoragePath        string       // path to tarball storage directory
	JWTSecret          string       // HMAC secret for session JWTs (min 16 chars)
	BaseURL            string       // public base URL for email links, e.g. "https://registry.example.com"
	Email              email.Config // optional SMTP settings
	CORSAllowedOrigins []string     // browser origins allowed to call the API cross-site; empty means same-origin only
	// OrgQuotaBytes caps the tarball bytes one organization may hold. Zero means no quota.
	OrgQuotaBytes int64
	// Limits bound one package upload. Zero fields take handlers.DefaultLimits.
	Limits handlers.Limits
	// Registration is who may create an account. The zero value is closed.
	Registration handlers.Registration
	// TrustedProxies are the addresses or CIDR ranges of reverse proxies whose
	// X-Forwarded-For is believed. Empty trusts none.
	TrustedProxies []string
	// RateLimits are the allowances; a zero count takes its default.
	RateLimits ratelimit.Limits
	// Now is the clock the rate limits read; nil means the wall clock.
	Now func() time.Time
	// EnforceVersionCheck refuses a service publish whose breaking change has no
	// major version bump. Off (the default), it is stored and reported as a warning.
	EnforceVersionCheck bool
	// TOTPKey encrypts two-factor secrets at rest (AES-256-GCM): 32 bytes as
	// base64 or hex. Empty stores them plain and warns at start-up.
	TOTPKey string
}

// withDefaultLimits fills the unset fields of l from handlers.DefaultLimits
// and rejects a negative value.
func withDefaultLimits(l handlers.Limits) (handlers.Limits, error) {
	if l.UploadBytes < 0 || l.UnpackedBytes < 0 || l.Files < 0 {
		return l, fmt.Errorf("package limits must not be negative")
	}
	def := handlers.DefaultLimits()
	if l.UploadBytes == 0 {
		l.UploadBytes = def.UploadBytes
	}
	if l.UnpackedBytes == 0 {
		l.UnpackedBytes = def.UnpackedBytes
	}
	if l.Files == 0 {
		l.Files = def.Files
	}
	if !l.Valid() {
		return l, fmt.Errorf("package limits must be at most %d bytes and %d files", handlers.MaxLimitBytes, handlers.MaxLimitFiles)
	}
	return l, nil
}

// Server is the assembled registry HTTP server.
type Server struct {
	cfg      Config
	db       *db.DB
	store    storage.Backend
	mux      *http.ServeMux
	throttle *handlers.Throttle
	cors     corsPolicy
	reqLog   *slog.Logger // one JSON line per request
}

// New creates and initialises a Server.
func New(cfg Config) (*Server, error) {
	if cfg.JWTSecret == "" || len(cfg.JWTSecret) < 16 {
		return nil, errors.New("the secret must be at least 16 characters (--secret, VELD_SECRET or \"secret\" in registry.config.json)")
	}
	lim, err := withDefaultLimits(cfg.Limits)
	if err != nil {
		return nil, err
	}
	cfg.Limits = lim
	if cfg.OrgQuotaBytes < 0 {
		return nil, fmt.Errorf("the organization storage quota must not be negative")
	}
	reg, err := handlers.NewRegistration(cfg.Registration.Mode, cfg.Registration.Domains)
	if err != nil {
		return nil, err
	}
	cfg.Registration = reg
	if reg.Mode == handlers.RegistrationDomain && !cfg.Email.Enabled() {
		return nil, errors.New("registration mode domain needs email: set SMTP_HOST and SMTP_FROM (or the smtp section of the config file), so addresses can be verified")
	}
	totpBox, err := secretbox.New(cfg.TOTPKey)
	if err != nil {
		return nil, err
	}
	throttle, err := newThrottle(cfg)
	if err != nil {
		return nil, err
	}
	policy, err := newCORSPolicy(cfg.CORSAllowedOrigins)
	if err != nil {
		return nil, err
	}
	database, err := db.Open(cfg.DSN)
	if err != nil {
		return nil, fmt.Errorf("open db: %w", err)
	}
	if err := protectTOTP(database, totpBox); err != nil {
		database.Close()
		return nil, err
	}
	store, err := storage.NewLocal(cfg.StoragePath)
	if err != nil {
		return nil, fmt.Errorf("open storage: %w", err)
	}

	s := &Server{cfg: cfg, db: database, store: store, mux: http.NewServeMux(), throttle: throttle, cors: policy, reqLog: newRequestLogger(os.Stderr)}
	s.registerRoutes()
	handlers.WarmUp()
	return s, nil
}

// newThrottle builds the rate limiter and the trusted-proxy rules from cfg.
func newThrottle(cfg Config) (*handlers.Throttle, error) {
	if err := cfg.RateLimits.Validate(); err != nil {
		return nil, err
	}
	clients, err := clientip.New(cfg.TrustedProxies)
	if err != nil {
		return nil, fmt.Errorf("trusted proxies: %w", err)
	}
	return &handlers.Throttle{
		Limiter: ratelimit.New(cfg.Now),
		Limits:  cfg.RateLimits.WithDefaults(),
		Clients: clients,
	}, nil
}

// shutdownGrace is how long a shutdown waits for open requests to finish.
const shutdownGrace = 30 * time.Second

// Start runs the HTTP server until ctx is cancelled, then stops accepting
// connections and waits (up to shutdownGrace) for open requests to finish
// before it returns, so the caller can close the database safely.
func (s *Server) Start(ctx context.Context) error {
	ln, err := net.Listen("tcp", s.cfg.Addr)
	if err != nil {
		return err
	}
	log.Printf("Veld Registry listening on %s", ln.Addr())
	return serve(ctx, ln, s.Handler(), shutdownGrace)
}

func serve(ctx context.Context, ln net.Listener, h http.Handler, grace time.Duration) error {
	srv := &http.Server{
		Handler: h,
		// Slow headers are cut off quickly; the body and the response get the
		// per-route deadlines of withLimits, so a large upload on a slow link
		// is not killed at a fixed 30 s.
		ReadHeaderTimeout: 10 * time.Second,
		IdleTimeout:       120 * time.Second,
	}
	served := make(chan error, 1)
	go func() { served <- srv.Serve(ln) }()
	select {
	case err := <-served:
		return err // the listener failed; Serve never returns nil
	case <-ctx.Done():
	}
	log.Printf("shutting down: waiting up to %s for open requests", grace)
	shutCtx, cancel := context.WithTimeout(context.Background(), grace)
	defer cancel()
	if err := srv.Shutdown(shutCtx); err != nil {
		return fmt.Errorf("shutdown: %w", err)
	}
	return nil
}

// Close releases database resources.
func (s *Server) Close() { s.db.Close() }

// ── Route registration ─────────────────────────────────────────────────────────

func (s *Server) registerRoutes() {
	s.registerHealth()
	authH := &handlers.AuthHandler{
		DB:           s.db,
		JWTSecret:    s.cfg.JWTSecret,
		Email:        s.cfg.Email,
		BaseURL:      s.cfg.BaseURL,
		Registration: s.cfg.Registration,
		Throttle:     s.throttle,
	}
	orgH := &handlers.OrgHandler{DB: s.db, Email: s.cfg.Email, BaseURL: s.cfg.BaseURL, Throttle: s.throttle}
	auditH := &handlers.AuditHandler{DB: s.db}
	pkgH := &handlers.PackageHandler{
		DB:                   s.db,
		Blobs:                blobs.New(s.db, s.store),
		Limits:               s.cfg.Limits,
		RequireVerifiedEmail: s.cfg.Email.Enabled(),
		OrgQuotaBytes:        s.cfg.OrgQuotaBytes,
		Email:                s.cfg.Email,
		Throttle:             s.throttle,
		EnforceVersionCheck:  s.cfg.EnforceVersionCheck,
	}
	webH := &handlers.WebHandler{}

	// ── Authorization matrix ────────────────────────────────────────────────
	// Every API route is listed here with what it demands from the caller.
	// Sessions hold every scope; API tokens need the scope named. Handlers add
	// resource checks (org role, org-bound tokens) on top.
	authn := serverauth.NewAuthenticator(s.db, s.cfg.JWTSecret)
	authn.BaseURL = s.cfg.BaseURL
	var (
		public      = serverauth.Requirement{Optional: true}
		anyCaller   = serverauth.Requirement{}
		sessionOnly = serverauth.Requirement{SessionOnly: true}
		writeScope  = serverauth.Requirement{Scope: serverauth.ScopeWrite}
		deleteScope = serverauth.Requirement{Scope: serverauth.ScopeDelete}
		adminScope  = serverauth.Requirement{Scope: serverauth.ScopeAdmin}
	)
	routes := []struct {
		pattern string
		need    *serverauth.Requirement // nil: no credential is read at all
		handler http.HandlerFunc
	}{
		// Auth
		{"POST /api/v1/auth/register", nil, authH.Register},
		{"POST /api/v1/auth/login", nil, authH.Login},
		{"POST /api/v1/auth/logout", nil, authH.Logout},
		{"POST /api/v1/auth/change-password", &sessionOnly, authH.ChangePassword},
		{"POST /api/v1/auth/logout-all", &sessionOnly, authH.LogoutAll},
		{"POST /api/v1/auth/totp-login", nil, authH.TOTPLogin}, // checks its own second-factor token
		{"POST /api/v1/auth/verify-email", nil, authH.VerifyEmail},
		{"GET /api/v1/auth/me", &anyCaller, authH.Me},
		{"POST /api/v1/auth/setup-totp", &sessionOnly, authH.SetupTOTP},
		{"POST /api/v1/auth/confirm-totp", &sessionOnly, authH.ConfirmTOTP},
		{"DELETE /api/v1/auth/totp", &sessionOnly, authH.DisableTOTP},
		{"POST /api/v1/auth/resend-verification", &sessionOnly, authH.ResendVerification},

		// Tokens (F-REG-03): a session manages all of its user's tokens; an
		// admin-scoped API token only creates tokens no stronger than itself,
		// and lists and deletes only the ones it created (auth.LimitToParent).
		{"GET /api/v1/tokens", &adminScope, authH.ListTokens},
		{"POST /api/v1/tokens", &adminScope, authH.CreateToken},
		{"DELETE /api/v1/tokens/{id}", &adminScope, authH.DeleteToken},

		// Stats
		{"GET /api/v1/stats", nil, authH.Stats},

		// Orgs
		{"GET /api/v1/orgs", &public, orgH.ListOrgs},
		{"POST /api/v1/orgs", &adminScope, orgH.CreateOrg},
		{"GET /api/v1/orgs/{org}", &public, orgH.GetOrg},
		{"PATCH /api/v1/orgs/{org}", &adminScope, orgH.UpdateOrg},
		{"GET /api/v1/orgs/{org}/audit", &adminScope, auditH.List},
		{"POST /api/v1/orgs/{org}/members", &adminScope, orgH.AddMember},
		{"GET /api/v1/orgs/{org}/invitations", &adminScope, orgH.ListOrgInvitations},
		{"POST /api/v1/orgs/{org}/invitations", &adminScope, orgH.CreateInvitation},
		{"DELETE /api/v1/orgs/{org}/invitations/{id}", &adminScope, orgH.CancelInvitation},
		{"GET /api/v1/invitations", &sessionOnly, orgH.MyInvitations},
		{"POST /api/v1/invitations/{id}/accept", &sessionOnly, orgH.AcceptInvitation},
		{"POST /api/v1/invitations/{id}/decline", &sessionOnly, orgH.DeclineInvitation},
		{"DELETE /api/v1/orgs/{org}/members/{username}", &adminScope, orgH.RemoveMember},
		{"POST /api/v1/orgs/{org}/transfer", &adminScope, orgH.Transfer},

		// Packages
		{"GET /api/v1/packages", &public, pkgH.ListPackages},
		{"POST /api/v1/packages", &writeScope, pkgH.Publish},
		{"GET /api/v1/packages/{org}/{name}", &public, pkgH.GetPackage},
		{"PATCH /api/v1/packages/{org}/{name}", &writeScope, pkgH.SetVisibility},
		{"GET /api/v1/packages/{org}/{name}/versions", &public, pkgH.ListVersions},
		{"GET /api/v1/packages/{org}/{name}/dependents", &public, pkgH.ListDependents},
		{"GET /api/v1/packages/{org}/{name}/deployments", &public, pkgH.ListDeployments},
		{"POST /api/v1/packages/{org}/{name}/deployments", &writeScope, pkgH.RecordDeployment},
		{"GET /api/v1/packages/{org}/{name}/{version}/download", &public, pkgH.Download},
		{"POST /api/v1/packages/{org}/{name}/deprecate", &writeScope, pkgH.DeprecateRange},
		{"POST /api/v1/packages/{org}/{name}/{version}/deprecate", &writeScope, pkgH.DeprecateVersion},
		{"POST /api/v1/packages/{org}/{name}/{version}/yank", &writeScope, pkgH.YankVersion},
		{"DELETE /api/v1/packages/{org}/{name}/{version}/yank", &writeScope, pkgH.UnyankVersion},
		{"DELETE /api/v1/packages/{org}/{name}/{version}", &deleteScope, pkgH.DeleteVersion},
	}
	for _, rt := range routes {
		var h http.Handler = rt.handler
		if rt.need != nil {
			h = s.gateUnverified(rt.pattern, h)
			h = authn.Require(*rt.need)(h)
		}
		s.mux.Handle(rt.pattern, withLimits(limitsFor(rt.pattern), h))
	}

	// ── Web UI ──────────────────────────────────────────────────────────────
	// All non-API routes serve the SPA index (hash routing handles the rest client-side)
	s.registerAPIFallback(func(w http.ResponseWriter, r *http.Request) { webH.ServeIndex(w, r) })
	s.mux.HandleFunc("GET /assets/{file}", webH.ServeAsset)
	s.mux.HandleFunc("/", func(w http.ResponseWriter, r *http.Request) {
		webH.ServeIndex(w, r)
	})
}

// ── Middleware ─────────────────────────────────────────────────────────────────

// requestLimits bound one route: the largest request body and how long
// reading the request and writing the response may take.
type requestLimits struct {
	maxBody      int64
	readTimeout  time.Duration
	writeTimeout time.Duration
}

var (
	// jsonLimits covers every JSON API route.
	jsonLimits = requestLimits{maxBody: 64 << 10, readTimeout: 30 * time.Second, writeTimeout: 60 * time.Second}
	// publishLimits: the handler caps the upload itself (Config.Limits.UploadBytes).
	publishLimits = requestLimits{maxBody: 0, readTimeout: 10 * time.Minute, writeTimeout: 11 * time.Minute}
	// downloadLimits: a package of up to the upload limit to a slow client.
	downloadLimits = requestLimits{maxBody: 64 << 10, readTimeout: 30 * time.Second, writeTimeout: 10 * time.Minute}
)

func limitsFor(pattern string) requestLimits {
	switch pattern {
	case "POST /api/v1/packages":
		return publishLimits
	case "GET /api/v1/packages/{org}/{name}/{version}/download":
		return downloadLimits
	default:
		return jsonLimits
	}
}

// withLimits applies l to every request of a route: a body larger than
// maxBody fails to read (maxBody 0 leaves it to the handler), and reading and
// writing get their own deadlines.
func withLimits(l requestLimits, next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		rc := http.NewResponseController(w)
		now := time.Now()
		// Errors mean the connection cannot take deadlines (e.g. in tests); the
		// body limit below still applies.
		_ = rc.SetReadDeadline(now.Add(l.readTimeout))
		_ = rc.SetWriteDeadline(now.Add(l.writeTimeout))
		if l.maxBody > 0 && r.Body != nil {
			r.Body = http.MaxBytesReader(w, r.Body, l.maxBody)
		}
		next.ServeHTTP(w, r)
	})
}

// Handler returns the server's complete HTTP handler, with the same CORS and
// logging wrapping Start uses. It lets tests serve the registry in-process.
func (s *Server) Handler() http.Handler {
	var inner http.Handler = s.mux
	if s.throttle != nil {
		inner = handlers.WithClientAddress(s.throttle.Clients, inner)
	}
	return requestLog(s.reqLog, securityHeaders(isHTTPS(s.cfg.BaseURL), apiNoStore(s.cors.wrap(inner))))
}

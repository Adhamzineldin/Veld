package handlers

import (
	"context"
	"errors"
	"fmt"
	"net"
	"net/http"
	"net/url"
	"strconv"

	serverauth "github.com/Adhamzineldin/Veld/registry/internal/server/auth"
	"github.com/Adhamzineldin/Veld/registry/internal/server/clientip"
	"github.com/Adhamzineldin/Veld/registry/internal/server/db"
	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

type clientAddrKey struct{}

// WithClientAddress resolves each request's client address with res and keeps it
// on the request context for clientIP, so audit rows record the same address the
// rate limits use: the peer, or X-Forwarded-For when the peer is a trusted proxy.
func WithClientAddress(res *clientip.Resolver, next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		ctx := context.WithValue(r.Context(), clientAddrKey{}, res.Client(r))
		next.ServeHTTP(w, r.WithContext(ctx))
	})
}

// clientIP is the address a request came from, without the port: the address
// WithClientAddress resolved, or the connection's peer when the request did not
// pass through it. A forwarded header is never trusted on its own, so an audit
// row never records a client-supplied address.
func clientIP(r *http.Request) string {
	if addr, ok := r.Context().Value(clientAddrKey{}).(string); ok && addr != "" {
		return addr
	}
	host, _, err := net.SplitHostPort(r.RemoteAddr)
	if err != nil {
		return r.RemoteAddr
	}
	return host
}

// versionAudit is the audit entry of a change to one version of pkg, made by
// the caller of r. The target is written as @org/name@version.
func versionAudit(r *http.Request, pkg *models.Package, version string, detail map[string]any) db.AuditEntry {
	ev := db.AuditEntry{OrgID: pkg.OrgID, IP: clientIP(r), Detail: detail,
		Target: fmt.Sprintf("@%s/%s@%s", r.PathValue("org"), pkg.Name, version)}
	if u := serverauth.GetUser(r); u != nil {
		ev.ActorID = u.ID
	}
	return ev
}

// AuditHandler serves an organization's audit log to its owners.
type AuditHandler struct{ DB *db.DB }

const (
	auditDefaultLimit = 50
	auditMaxLimit     = 200
)

// auditPage reads the limit and cursor query parameters. The cursor is the
// id of the last event of the previous page; 0 means the first page.
func auditPage(q url.Values) (limit int, before int64, err error) {
	limit = auditDefaultLimit
	if s := q.Get("limit"); s != "" {
		limit, err = strconv.Atoi(s)
		if err != nil || limit < 1 || limit > auditMaxLimit {
			return 0, 0, fmt.Errorf("limit must be between 1 and %d", auditMaxLimit)
		}
	}
	if s := q.Get("cursor"); s != "" {
		before, err = strconv.ParseInt(s, 10, 64)
		if err != nil || before < 1 {
			return 0, 0, errors.New("cursor is invalid")
		}
	}
	return limit, before, nil
}

// List handles GET /api/v1/orgs/{org}/audit?limit=&cursor=. Only an owner of
// the org can read it. The response holds one page, newest first, and
// next_cursor to fetch the next page ("" on the last one).
func (h *AuditHandler) List(w http.ResponseWriter, r *http.Request) {
	u := serverauth.GetUser(r)
	if u == nil {
		jsonError(w, "unauthorized", http.StatusUnauthorized)
		return
	}
	org, err := h.DB.GetOrgByName(r.PathValue("org"))
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	if org == nil || !serverauth.TokenAllowsOrg(r, org.ID) {
		jsonError(w, "org not found", http.StatusNotFound)
		return
	}
	m, err := h.DB.GetOrgMember(org.ID, u.ID)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	if m == nil || !serverauth.Role(m.Role).AtLeast(serverauth.RoleOwner) {
		jsonError(w, "only owners can read the audit log", http.StatusForbidden)
		return
	}
	limit, before, err := auditPage(r.URL.Query())
	if err != nil {
		jsonError(w, err.Error(), http.StatusBadRequest)
		return
	}
	// One extra row tells whether another page exists.
	events, err := h.DB.ListAuditEvents(org.ID, before, limit+1)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	next := ""
	if len(events) > limit {
		events = events[:limit]
		next = strconv.FormatInt(events[limit-1].ID, 10)
	}
	if events == nil {
		events = []*models.AuditEvent{}
	}
	jsonOK(w, map[string]any{"events": events, "next_cursor": next})
}

// packageAudit is the audit entry of a change to pkg as a whole, made by the
// caller of r. The target is written as @org/name.
func packageAudit(r *http.Request, pkg *models.Package, detail map[string]any) db.AuditEntry {
	ev := versionAudit(r, pkg, "", detail)
	ev.Target = fmt.Sprintf("@%s/%s", r.PathValue("org"), pkg.Name)
	return ev
}

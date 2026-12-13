package handlers

import (
	"fmt"
	"net"
	"net/http"

	serverauth "github.com/Adhamzineldin/Veld/registry/internal/server/auth"
	"github.com/Adhamzineldin/Veld/registry/internal/server/db"
	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

// clientIP is the address a request came from, without the port. It is the
// connection's peer address; forwarded headers are not trusted here, so an
// audit row never records a client-supplied address.
func clientIP(r *http.Request) string {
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

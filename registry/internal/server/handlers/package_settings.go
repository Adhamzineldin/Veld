package handlers

import (
	"encoding/json"
	"fmt"
	"net/http"

	serverauth "github.com/Adhamzineldin/Veld/registry/internal/server/auth"
	"github.com/Adhamzineldin/Veld/registry/internal/server/db"
	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

type updateVisibilityBody struct {
	Visibility *string `json:"visibility"`
}

// SetVisibility handles PATCH /api/v1/packages/{org}/{name}: an owner or admin
// of the organization sets the package to public or private. A caller who
// cannot see the package gets 404, as for any package the caller may not see.
func (h *PackageHandler) SetVisibility(w http.ResponseWriter, r *http.Request) {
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
		jsonError(w, "not found", http.StatusNotFound)
		return
	}
	pkg, err := h.DB.GetPackage(org.ID, r.PathValue("name"))
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	if pkg == nil || !canSee(r, h.DB, org.ID, pkg) {
		jsonError(w, "not found", http.StatusNotFound)
		return
	}
	member, err := h.DB.GetOrgMember(org.ID, u.ID)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	if member == nil || !serverauth.Role(member.Role).AtLeast(serverauth.RoleAdmin) {
		jsonError(w, "only owners and admins can change a package's visibility", http.StatusForbidden)
		return
	}
	var body updateVisibilityBody
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil || body.Visibility == nil {
		jsonError(w, `body must set "visibility" to "public" or "private"`, http.StatusBadRequest)
		return
	}
	if !validVisibility(*body.Visibility) {
		jsonError(w, `visibility must be "public" or "private"`, http.StatusBadRequest)
		return
	}
	ev := db.AuditEntry{ActorID: u.ID, OrgID: org.ID, IP: clientIP(r),
		Target: fmt.Sprintf("@%s/%s", org.Name, pkg.Name)}
	if err := h.DB.SetPackageVisibility(pkg.ID, *body.Visibility, ev); err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	pkg.Visibility = *body.Visibility
	jsonOK(w, map[string]*models.Package{"package": pkg})
}

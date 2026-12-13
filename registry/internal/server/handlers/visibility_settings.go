package handlers

import (
	"encoding/json"
	"net/http"

	serverauth "github.com/Adhamzineldin/Veld/registry/internal/server/auth"
	"github.com/Adhamzineldin/Veld/registry/internal/server/db"
)

// visibilityPublic and visibilityPrivate are the two visibilities a package
// and an organization's default can take.
const (
	visibilityPublic  = "public"
	visibilityPrivate = "private"
)

// validVisibility reports whether v is public or private.
func validVisibility(v string) bool {
	return v == visibilityPublic || v == visibilityPrivate
}

type updateOrgBody struct {
	DefaultVisibility *string `json:"default_visibility"`
}

// UpdateOrg handles PATCH /api/v1/orgs/{org}: an owner or admin sets the
// organization's default visibility for new packages.
func (h *OrgHandler) UpdateOrg(w http.ResponseWriter, r *http.Request) {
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
	member, err := h.DB.GetOrgMember(org.ID, u.ID)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	if member == nil || !serverauth.Role(member.Role).AtLeast(serverauth.RoleAdmin) {
		jsonError(w, "only owners and admins can change the organization", http.StatusForbidden)
		return
	}
	var body updateOrgBody
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil || body.DefaultVisibility == nil {
		jsonError(w, `body must set "default_visibility" to "public" or "private"`, http.StatusBadRequest)
		return
	}
	if !validVisibility(*body.DefaultVisibility) {
		jsonError(w, `default_visibility must be "public" or "private"`, http.StatusBadRequest)
		return
	}
	ev := db.AuditEntry{ActorID: u.ID, IP: clientIP(r), Target: org.Name}
	if err := h.DB.SetOrgDefaultVisibility(org.ID, *body.DefaultVisibility, ev); err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	org.DefaultVisibility = *body.DefaultVisibility
	jsonOK(w, org)
}

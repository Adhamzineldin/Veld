package handlers

import (
	"encoding/json"
	"errors"
	"net/http"
	"time"

	serverauth "github.com/Adhamzineldin/Veld/registry/internal/server/auth"
	"github.com/Adhamzineldin/Veld/registry/internal/server/db"
	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

// OrgHandler handles organization endpoints.
type OrgHandler struct{ DB *db.DB }

type createOrgBody struct {
	Name        string `json:"name"`
	DisplayName string `json:"display_name"`
	Description string `json:"description"`
}

// CreateOrg handles POST /api/v1/orgs
func (h *OrgHandler) CreateOrg(w http.ResponseWriter, r *http.Request) {
	u := serverauth.GetUser(r)
	if u == nil {
		jsonError(w, "unauthorized", http.StatusUnauthorized)
		return
	}
	var body createOrgBody
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil || body.Name == "" {
		jsonError(w, "name is required", http.StatusBadRequest)
		return
	}

	// Validate name: lowercase letters, digits, hyphens only
	for _, c := range body.Name {
		if !((c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c == '-') {
			jsonError(w, "org name must be lowercase letters, digits and hyphens only", http.StatusBadRequest)
			return
		}
	}

	org := &models.Org{
		ID:          serverauth.GenerateID(),
		Name:        body.Name,
		DisplayName: body.DisplayName,
		Description: body.Description,
		CreatedAt:   time.Now().UTC(),
	}
	if err := h.DB.CreateOrg(org); err != nil {
		jsonError(w, "org name already taken", http.StatusConflict)
		return
	}
	// Creator becomes owner
	h.DB.AddOrgMember(org.ID, u.ID, "owner")
	jsonCreated(w, org)
}

// ListOrgs handles GET /api/v1/orgs
func (h *OrgHandler) ListOrgs(w http.ResponseWriter, r *http.Request) {
	u := serverauth.GetUser(r)
	var orgs []*models.Org
	var err error
	if u != nil {
		orgs, err = h.DB.ListOrgsForUser(u.ID)
	} else {
		orgs, err = h.DB.ListOrgs()
	}
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	if orgs == nil {
		orgs = []*models.Org{}
	}
	jsonOK(w, orgs)
}

// GetOrg handles GET /api/v1/orgs/{org}
func (h *OrgHandler) GetOrg(w http.ResponseWriter, r *http.Request) {
	name := r.PathValue("org")
	org, err := h.DB.GetOrgByName(name)
	if err != nil || org == nil {
		jsonError(w, "org not found", http.StatusNotFound)
		return
	}
	members, _ := h.DB.ListOrgMembers(org.ID)
	userID, tokenOrgID := packageViewer(r)
	packages, _ := h.DB.ListPackagesForOrg(org.ID, userID, tokenOrgID)
	if members == nil {
		members = []*models.OrgMember{}
	}
	if packages == nil {
		packages = []*models.Package{}
	}
	jsonOK(w, map[string]interface{}{
		"org":      org,
		"members":  members,
		"packages": packages,
	})
}

type addMemberBody struct {
	Username string `json:"username"`
	Role     string `json:"role"`
}

// AddMember handles POST /api/v1/orgs/{org}/members. It adds a member or
// changes an existing member's role, under the rules in auth.MembershipChange.
func (h *OrgHandler) AddMember(w http.ResponseWriter, r *http.Request) {
	var body addMemberBody
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		jsonError(w, "invalid request body", http.StatusBadRequest)
		return
	}
	if body.Username == "" {
		jsonError(w, "username is required", http.StatusBadRequest)
		return
	}
	role, err := serverauth.ParseRole(body.Role)
	if err != nil {
		jsonError(w, err.Error(), http.StatusBadRequest)
		return
	}
	h.changeMember(w, r, body.Username, role, func(orgID, userID string) error {
		return h.DB.AddOrgMember(orgID, userID, string(role))
	}, func() { jsonOK(w, map[string]string{"message": "member saved"}) })
}

// RemoveMember handles DELETE /api/v1/orgs/{org}/members/{username}.
func (h *OrgHandler) RemoveMember(w http.ResponseWriter, r *http.Request) {
	h.changeMember(w, r, r.PathValue("username"), serverauth.RoleNone, h.DB.RemoveOrgMember,
		func() { jsonNoContent(w) })
}

// changeMember loads everything the membership policy needs, checks it, and
// applies the change. Every member mutation goes through here.
func (h *OrgHandler) changeMember(w http.ResponseWriter, r *http.Request, username string, next serverauth.Role,
	apply func(orgID, userID string) error, respond func()) {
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
	target, err := h.DB.GetUserByUsername(username)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	if target == nil {
		jsonError(w, "user not found", http.StatusNotFound)
		return
	}
	actorRole, err := h.memberRole(org.ID, u.ID)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	currentRole, err := h.memberRole(org.ID, target.ID)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	owners, err := h.DB.CountOrgOwners(org.ID)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	change := serverauth.MembershipChange{Actor: actorRole, Current: currentRole, Next: next, Owners: owners}
	if err := change.Check(); err != nil {
		status := http.StatusForbidden
		if errors.Is(err, serverauth.ErrLastOwner) {
			status = http.StatusConflict
		}
		jsonError(w, err.Error(), status)
		return
	}
	if err := apply(org.ID, target.ID); err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	respond()
}

// memberRole returns userID's role in orgID, or RoleNone if not a member.
func (h *OrgHandler) memberRole(orgID, userID string) (serverauth.Role, error) {
	m, err := h.DB.GetOrgMember(orgID, userID)
	if err != nil {
		return serverauth.RoleNone, err
	}
	if m == nil {
		return serverauth.RoleNone, nil
	}
	return serverauth.Role(m.Role), nil
}

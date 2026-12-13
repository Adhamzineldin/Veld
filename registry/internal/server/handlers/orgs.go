package handlers

import (
	"encoding/json"
	"errors"
	"net/http"
	"time"

	serverauth "github.com/Adhamzineldin/Veld/registry/internal/server/auth"
	"github.com/Adhamzineldin/Veld/registry/internal/server/db"
	"github.com/Adhamzineldin/Veld/registry/internal/server/email"
	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

// OrgHandler handles organization endpoints.
type OrgHandler struct {
	DB       *db.DB
	Email    email.Config
	BaseURL  string
	Throttle *Throttle
}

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

	if err := validateNewOrg(body); err != nil {
		jsonError(w, err.Error(), http.StatusBadRequest)
		return
	}

	org := &models.Org{
		ID:                serverauth.GenerateID(),
		Name:              body.Name,
		DisplayName:       body.DisplayName,
		Description:       body.Description,
		CreatedAt:         time.Now().UTC(),
		DefaultVisibility: "public",
	}
	if err := h.DB.CreateOrgWithOwner(org, u.ID, db.AuditEntry{IP: clientIP(r)}); err != nil {
		if db.IsUniqueViolation(err) {
			jsonError(w, "org name already taken", http.StatusConflict)
			return
		}
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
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
	members, err := h.DB.ListOrgMembers(org.ID)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	members = membersForViewer(r, org.ID, members)
	userID, tokenOrgID := packageViewer(r)
	packages, err := h.DB.ListPackagesForOrg(org.ID, userID, tokenOrgID)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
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

// AddMember handles POST /api/v1/orgs/{org}/members. For someone who is not a
// member it creates an invitation (202 with the invitation): the person joins
// only by accepting it. For an existing member it changes the role, under the
// rules in auth.MembershipChange, as before.
func (h *OrgHandler) AddMember(w http.ResponseWriter, r *http.Request) {
	username, role, ok := readInviteBody(w, r)
	if !ok {
		return
	}
	if h.isMember(w, r, username) {
		h.changeMember(w, r, username, role,
			func() { jsonOK(w, map[string]string{"message": "member saved"}) })
		return
	}
	h.invite(w, r, username, role, http.StatusAccepted)
}

// isMember reports whether username already belongs to the org of the request.
// It stays quiet unless the caller may manage the org, so that refusals and
// lookups of unknown users come from the shared paths in the same order.
func (h *OrgHandler) isMember(w http.ResponseWriter, r *http.Request, username string) bool {
	u := serverauth.GetUser(r)
	org, err := h.DB.GetOrgByName(r.PathValue("org"))
	if u == nil || err != nil || org == nil || !serverauth.TokenAllowsOrg(r, org.ID) {
		return false
	}
	role, err := h.DB.GetOrgMember(org.ID, u.ID)
	if err != nil || role == nil || serverauth.CheckManager(serverauth.Role(role.Role)) != nil {
		return false
	}
	target, err := h.DB.GetUserByUsername(username)
	if err != nil || target == nil {
		return false
	}
	m, err := h.DB.GetOrgMember(org.ID, target.ID)
	return err == nil && m != nil
}

// RemoveMember handles DELETE /api/v1/orgs/{org}/members/{username}.
func (h *OrgHandler) RemoveMember(w http.ResponseWriter, r *http.Request) {
	h.changeMember(w, r, r.PathValue("username"), serverauth.RoleNone,
		func() { jsonNoContent(w) })
}

// orgFor resolves the org named in the path, which the caller's credential
// must be allowed on. It answers the error itself and returns ok=false when
// the request must stop.
func (h *OrgHandler) orgFor(w http.ResponseWriter, r *http.Request) (*models.Org, bool) {
	org, err := h.DB.GetOrgByName(r.PathValue("org"))
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return nil, false
	}
	if org == nil || !serverauth.TokenAllowsOrg(r, org.ID) {
		jsonError(w, "org not found", http.StatusNotFound)
		return nil, false
	}
	return org, true
}

// targetUser resolves the user named username. It answers the error itself
// and returns ok=false when the request must stop.
func (h *OrgHandler) targetUser(w http.ResponseWriter, username string) (*models.User, bool) {
	target, err := h.DB.GetUserByUsername(username)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return nil, false
	}
	if target == nil {
		jsonError(w, "user not found", http.StatusNotFound)
		return nil, false
	}
	return target, true
}

// callerRole is the role of userID in orgID, RoleNone for a non-member. It
// answers a database failure itself and returns ok=false when the request
// must stop.
func (h *OrgHandler) callerRole(w http.ResponseWriter, orgID, userID string) (serverauth.Role, bool) {
	m, err := h.DB.GetOrgMember(orgID, userID)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return serverauth.RoleNone, false
	}
	if m == nil {
		return serverauth.RoleNone, true
	}
	return serverauth.Role(m.Role), true
}

// changeMember checks a membership change against auth.MembershipChange and
// applies it, both inside one locked transaction (db.ChangeMember). Every
// member mutation goes through here.
func (h *OrgHandler) changeMember(w http.ResponseWriter, r *http.Request, username string, next serverauth.Role,
	respond func()) {
	u := serverauth.GetUser(r)
	if u == nil {
		jsonError(w, "unauthorized", http.StatusUnauthorized)
		return
	}
	org, ok := h.orgFor(w, r)
	if !ok {
		return
	}
	// Only owners and admins manage members. The check runs before the target
	// lookup, so a caller who may not manage members cannot probe usernames.
	role, ok := h.callerRole(w, org.ID, u.ID)
	if !ok {
		return
	}
	if err := serverauth.CheckManager(role); err != nil {
		jsonError(w, err.Error(), http.StatusForbidden)
		return
	}
	target, ok := h.targetUser(w, username)
	if !ok {
		return
	}
	var refused error
	err := h.DB.ChangeMember(org.ID, u.ID, target.ID, string(next), func(actor, current string, owners int) error {
		change := serverauth.MembershipChange{
			Actor: serverauth.Role(actor), Current: serverauth.Role(current), Next: next, Owners: owners,
		}
		refused = change.Check()
		return refused
	}, db.AuditEntry{Target: target.Username, IP: clientIP(r)})
	switch {
	case refused != nil && errors.Is(refused, serverauth.ErrLastOwner):
		jsonError(w, refused.Error(), http.StatusConflict)
	case refused != nil:
		jsonError(w, refused.Error(), http.StatusForbidden)
	case err != nil:
		jsonError(w, "server error", http.StatusInternalServerError)
	default:
		respond()
	}
}

// membersForViewer hides members' email addresses from anyone who is not a
// member of the org (through a credential allowed on it). Usernames and roles
// stay public, like an org page on a code host.
func membersForViewer(r *http.Request, orgID string, members []*models.OrgMember) []*models.OrgMember {
	u := serverauth.GetUser(r)
	if u != nil && serverauth.TokenAllowsOrg(r, orgID) {
		for _, m := range members {
			if m.UserID == u.ID {
				return members
			}
		}
	}
	out := make([]*models.OrgMember, len(members))
	for i, m := range members {
		c := *m
		c.Email = ""
		out[i] = &c
	}
	return out
}

type transferBody struct {
	Username string `json:"username"`
}

// Transfer handles POST /api/v1/orgs/{org}/transfer {"username"}. The caller,
// an owner, hands the organization to an existing member and becomes an admin.
func (h *OrgHandler) Transfer(w http.ResponseWriter, r *http.Request) {
	u := serverauth.GetUser(r)
	if u == nil {
		jsonError(w, "unauthorized", http.StatusUnauthorized)
		return
	}
	var body transferBody
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil || body.Username == "" {
		jsonError(w, "username is required", http.StatusBadRequest)
		return
	}
	org, ok := h.orgFor(w, r)
	if !ok {
		return
	}
	// The owner check comes before the target lookup, so a caller who is not
	// an owner cannot tell an unknown username from a known one.
	role, ok := h.callerRole(w, org.ID, u.ID)
	if !ok {
		return
	}
	if !role.AtLeast(serverauth.RoleOwner) {
		jsonError(w, serverauth.ErrTransferForbidden.Error(), http.StatusForbidden)
		return
	}
	target, ok := h.targetUser(w, body.Username)
	if !ok {
		return
	}
	var refused error
	err := h.DB.TransferOwnership(org.ID, u.ID, target.ID, func(actor, current string, self bool) error {
		refused = serverauth.CheckTransfer(serverauth.Role(actor), serverauth.Role(current), self)
		return refused
	}, db.AuditEntry{Target: target.Username, IP: clientIP(r)})
	switch {
	case errors.Is(refused, serverauth.ErrTransferForbidden):
		jsonError(w, refused.Error(), http.StatusForbidden)
	case errors.Is(refused, serverauth.ErrTransferNotMember):
		jsonError(w, refused.Error(), http.StatusConflict)
	case errors.Is(refused, serverauth.ErrTransferSelf):
		jsonError(w, refused.Error(), http.StatusBadRequest)
	case err != nil:
		jsonError(w, "server error", http.StatusInternalServerError)
	default:
		jsonOK(w, map[string]string{"message": "ownership transferred"})
	}
}

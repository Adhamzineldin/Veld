package handlers

import (
	"encoding/json"
	"errors"
	"log"
	"net/http"
	"strings"

	serverauth "github.com/Adhamzineldin/Veld/registry/internal/server/auth"
	"github.com/Adhamzineldin/Veld/registry/internal/server/db"
	"github.com/Adhamzineldin/Veld/registry/internal/server/email"
	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

// grantCheck is the db.InviteCheck of the membership rules: the inviter must
// be allowed to add a member with the invited role.
func grantCheck(inviter, role string, owners int) error {
	return serverauth.MembershipChange{
		Actor: serverauth.Role(inviter), Current: serverauth.RoleNone, Next: serverauth.Role(role), Owners: owners,
	}.Check()
}

// invite creates the invitation of username with role to the org of the
// request. It answers the request itself; created is the success status.
func (h *OrgHandler) invite(w http.ResponseWriter, r *http.Request, username string, role serverauth.Role, created int) {
	u := serverauth.GetUser(r)
	if u == nil {
		jsonError(w, "unauthorized", http.StatusUnauthorized)
		return
	}
	org, ok := h.orgFor(w, r)
	if !ok {
		return
	}
	// Managers only, checked before the target lookup so nobody else can
	// probe usernames.
	callerRole, ok := h.callerRole(w, org.ID, u.ID)
	if !ok {
		return
	}
	if err := serverauth.CheckManager(callerRole); err != nil {
		jsonError(w, err.Error(), http.StatusForbidden)
		return
	}
	target, ok := h.targetUser(w, username)
	if !ok {
		return
	}
	if !h.Throttle.take(w, "invite|"+u.ID, h.Throttle.Limits.InvitationsRule()) {
		return
	}
	inv, err := h.DB.CreateInvitation(serverauth.GenerateID(), org.ID, u.ID, target.ID, string(role),
		grantCheck)
	switch {
	case errors.Is(err, db.ErrAlreadyMember), errors.Is(err, db.ErrAlreadyInvited):
		jsonError(w, err.Error(), http.StatusConflict)
	case errors.Is(err, serverauth.ErrMembershipForbidden):
		jsonError(w, err.Error(), http.StatusForbidden)
	case err != nil:
		jsonError(w, "server error", http.StatusInternalServerError)
	default:
		h.mailInvitation(target, inv)
		w.Header().Set("Content-Type", "application/json")
		w.WriteHeader(created)
		_ = json.NewEncoder(w).Encode(inv)
	}
}

// mailInvitation sends the invitee one notice, in the background. It sends
// nothing when e-mail is not configured, and a failure only reaches the log.
func (h *OrgHandler) mailInvitation(target *models.User, inv *models.Invitation) {
	if !h.Email.Enabled() {
		return
	}
	link := strings.TrimRight(h.BaseURL, "/") + "/#/invitations"
	body := email.InvitationEmail(target.Username, inv.Org, inv.InvitedBy, inv.Role, link)
	go func() {
		if err := email.Send(h.Email, target.Email, "Veld Registry: invitation to "+inv.Org, body); err != nil {
			log.Printf("[email] ERROR sending invitation %s to user %s: %v", inv.ID, target.ID, err)
		}
	}()
}

// CreateInvitation handles POST /api/v1/orgs/{org}/invitations
// {"username","role"}: 201 with the invitation.
func (h *OrgHandler) CreateInvitation(w http.ResponseWriter, r *http.Request) {
	username, role, ok := readInviteBody(w, r)
	if !ok {
		return
	}
	h.invite(w, r, username, role, http.StatusCreated)
}

func readInviteBody(w http.ResponseWriter, r *http.Request) (string, serverauth.Role, bool) {
	var body addMemberBody
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		jsonError(w, "invalid request body", http.StatusBadRequest)
		return "", "", false
	}
	if body.Username == "" {
		jsonError(w, "username is required", http.StatusBadRequest)
		return "", "", false
	}
	role, err := serverauth.ParseRole(body.Role)
	if err != nil {
		jsonError(w, err.Error(), http.StatusBadRequest)
		return "", "", false
	}
	return body.Username, role, true
}

// managedOrg resolves the org of the path for a caller who manages it.
func (h *OrgHandler) managedOrg(w http.ResponseWriter, r *http.Request) (*models.Org, bool) {
	u := serverauth.GetUser(r)
	if u == nil {
		jsonError(w, "unauthorized", http.StatusUnauthorized)
		return nil, false
	}
	org, ok := h.orgFor(w, r)
	if !ok {
		return nil, false
	}
	role, ok := h.callerRole(w, org.ID, u.ID)
	if !ok {
		return nil, false
	}
	if err := serverauth.CheckManager(role); err != nil {
		jsonError(w, err.Error(), http.StatusForbidden)
		return nil, false
	}
	return org, true
}

// ListOrgInvitations handles GET /api/v1/orgs/{org}/invitations (owners and
// admins): the open invitations of the org.
func (h *OrgHandler) ListOrgInvitations(w http.ResponseWriter, r *http.Request) {
	org, ok := h.managedOrg(w, r)
	if !ok {
		return
	}
	list, err := h.DB.ListOrgInvitations(org.ID)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	if list == nil {
		list = []*models.Invitation{}
	}
	jsonOK(w, list)
}

// CancelInvitation handles DELETE /api/v1/orgs/{org}/invitations/{id}.
func (h *OrgHandler) CancelInvitation(w http.ResponseWriter, r *http.Request) {
	org, ok := h.managedOrg(w, r)
	if !ok {
		return
	}
	err := h.DB.CancelInvitation(org.ID, r.PathValue("id"))
	switch {
	case errors.Is(err, db.ErrNoInvitation):
		jsonError(w, "invitation not found", http.StatusNotFound)
	case err != nil:
		jsonError(w, "server error", http.StatusInternalServerError)
	default:
		jsonNoContent(w)
	}
}

// MyInvitations handles GET /api/v1/invitations: the caller's open invitations.
func (h *OrgHandler) MyInvitations(w http.ResponseWriter, r *http.Request) {
	u := serverauth.GetUser(r)
	if u == nil {
		jsonError(w, "unauthorized", http.StatusUnauthorized)
		return
	}
	list, err := h.DB.ListUserInvitations(u.ID)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	if list == nil {
		list = []*models.Invitation{}
	}
	jsonOK(w, list)
}

// AcceptInvitation handles POST /api/v1/invitations/{id}/accept.
func (h *OrgHandler) AcceptInvitation(w http.ResponseWriter, r *http.Request) {
	u := serverauth.GetUser(r)
	if u == nil {
		jsonError(w, "unauthorized", http.StatusUnauthorized)
		return
	}
	org, role, err := h.DB.AcceptInvitation(r.PathValue("id"), u.ID, grantCheck,
		db.AuditEntry{Target: u.Username, IP: clientIP(r)})
	switch {
	case errors.Is(err, db.ErrNoInvitation):
		jsonError(w, "invitation not found", http.StatusNotFound)
	case errors.Is(err, db.ErrInviteExpired):
		jsonError(w, err.Error(), http.StatusGone)
	case errors.Is(err, db.ErrInviteStale), errors.Is(err, db.ErrAlreadyMember):
		jsonError(w, err.Error(), http.StatusConflict)
	case err != nil:
		jsonError(w, "server error", http.StatusInternalServerError)
	default:
		jsonOK(w, map[string]string{"message": "invitation accepted", "org": org, "role": role})
	}
}

// DeclineInvitation handles POST /api/v1/invitations/{id}/decline.
func (h *OrgHandler) DeclineInvitation(w http.ResponseWriter, r *http.Request) {
	u := serverauth.GetUser(r)
	if u == nil {
		jsonError(w, "unauthorized", http.StatusUnauthorized)
		return
	}
	err := h.DB.DeclineInvitation(r.PathValue("id"), u.ID)
	switch {
	case errors.Is(err, db.ErrNoInvitation):
		jsonError(w, "invitation not found", http.StatusNotFound)
	case err != nil:
		jsonError(w, "server error", http.StatusInternalServerError)
	default:
		jsonNoContent(w)
	}
}

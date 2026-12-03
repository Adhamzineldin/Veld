package handlers

import (
	"net/http"

	serverauth "github.com/Adhamzineldin/Veld/registry/internal/server/auth"
	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

// orgMembers is the one lookup the visibility rule needs from the database.
type orgMembers interface {
	GetOrgMember(orgID, userID string) (*models.OrgMember, error)
}

// canSee reports whether the caller may see pkg, which belongs to orgID.
// A public package is visible to everyone. A private package is visible only
// to a member of its organization, and only through a credential allowed on
// that organization (an org-bound token for another org is refused).
// Callers answer 404 when it is false, exactly as for a package that does
// not exist, so a private package's existence is never revealed.
func canSee(r *http.Request, members orgMembers, orgID string, pkg *models.Package) bool {
	if pkg.Visibility != "private" {
		return true
	}
	u := serverauth.GetUser(r)
	if u == nil || !serverauth.TokenAllowsOrg(r, orgID) {
		return false
	}
	m, err := members.GetOrgMember(orgID, u.ID)
	return err == nil && m != nil
}

// visiblePackage resolves {org} and {name} from the path. It answers 404 and
// returns ok=false when either does not exist or the caller may not see it.
func (h *PackageHandler) visiblePackage(w http.ResponseWriter, r *http.Request) (*models.Org, *models.Package, bool) {
	org, err := h.DB.GetOrgByName(r.PathValue("org"))
	if err != nil || org == nil {
		jsonError(w, "not found", http.StatusNotFound)
		return nil, nil, false
	}
	pkg, err := h.DB.GetPackage(org.ID, r.PathValue("name"))
	if err != nil || pkg == nil || !canSee(r, h.DB, org.ID, pkg) {
		jsonError(w, "not found", http.StatusNotFound)
		return nil, nil, false
	}
	return org, pkg, true
}

// packageViewer is who is listing packages: the user ("" = anonymous, sees
// public packages only) and, for an org-bound token, its one organization.
func packageViewer(r *http.Request) (userID, orgID string) {
	if u := serverauth.GetUser(r); u != nil {
		userID = u.ID
	}
	if tok := serverauth.GetToken(r); tok != nil {
		orgID = tok.OrgID
	}
	return userID, orgID
}

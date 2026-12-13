package handlers

import (
	"encoding/json"
	"net/http"
	"strings"

	serverauth "github.com/Adhamzineldin/Veld/registry/internal/server/auth"
)

// maxYankReason bounds the reason shown to everyone who lists the version.
const maxYankReason = 500

// YankVersion handles POST /api/v1/packages/{org}/{name}/{version}/yank.
// The body is {"reason": "..."}; the reason is required.
func (h *PackageHandler) YankVersion(w http.ResponseWriter, r *http.Request) {
	h.changeYank(w, r, true)
}

// UnyankVersion handles DELETE /api/v1/packages/{org}/{name}/{version}/yank.
func (h *PackageHandler) UnyankVersion(w http.ResponseWriter, r *http.Request) {
	h.changeYank(w, r, false)
}

// changeYank yanks or restores one live version. Owners and admins may do
// either; the version's bytes never change. The caller is checked before the
// body is read.
func (h *PackageHandler) changeYank(w http.ResponseWriter, r *http.Request, yank bool) {
	pkg, ok := h.managedPackage(w, r, serverauth.RoleAdmin, "only owners and admins can yank versions")
	if !ok {
		return
	}
	reason := ""
	if yank {
		if reason, ok = yankReason(w, r); !ok {
			return
		}
	}
	ver, err := h.DB.GetPackageVersion(pkg.ID, r.PathValue("version"))
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	if ver == nil || ver.DeletedAt != nil {
		jsonError(w, "version not found", http.StatusNotFound)
		return
	}
	changed, err := h.DB.SetVersionYank(pkg.ID, ver.Version, yank, reason, versionAudit(r, pkg, ver.Version, nil))
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	if !changed {
		if yank {
			jsonError(w, "version is already yanked", http.StatusConflict)
		} else {
			jsonError(w, "version is not yanked", http.StatusConflict)
		}
		return
	}
	jsonOK(w, map[string]interface{}{"version": ver.Version, "yanked": yank})
}

// yankReason reads the required reason from the request body. It answers the
// error itself and returns ok=false when the reason is missing or too long.
func yankReason(w http.ResponseWriter, r *http.Request) (string, bool) {
	var body struct {
		Reason string `json:"reason"`
	}
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		jsonError(w, "invalid request body", http.StatusBadRequest)
		return "", false
	}
	reason := strings.TrimSpace(body.Reason)
	if reason == "" || len(reason) > maxYankReason {
		jsonError(w, "a yank needs a reason of 1 to 500 characters", http.StatusBadRequest)
		return "", false
	}
	return reason, true
}

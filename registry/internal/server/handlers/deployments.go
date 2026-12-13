package handlers

import (
	"encoding/json"
	"net/http"
	"regexp"
	"time"

	serverauth "github.com/Adhamzineldin/Veld/registry/internal/server/auth"
	"github.com/Adhamzineldin/Veld/registry/internal/server/db"
)

// environmentRe is the one shape of an environment name: lower-case, as the
// database constraint also requires.
var environmentRe = regexp.MustCompile(`^[a-z0-9][a-z0-9-]{0,31}$`)

// RecordDeployment handles POST /api/v1/packages/{org}/{name}/deployments. The
// body is {"environment": "prod", "version": "1.2.0"}; CI calls it after a
// rollout. Owners and admins may record; the version must be live.
func (h *PackageHandler) RecordDeployment(w http.ResponseWriter, r *http.Request) {
	pkg, ok := h.managedPackage(w, r, serverauth.RoleAdmin, "only owners and admins can record deployments")
	if !ok {
		return
	}
	var body struct {
		Environment string `json:"environment"`
		Version     string `json:"version"`
	}
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		jsonError(w, "invalid request body", http.StatusBadRequest)
		return
	}
	if !environmentRe.MatchString(body.Environment) {
		jsonError(w, "environment must be 1 to 32 lower-case letters, digits or '-'", http.StatusBadRequest)
		return
	}
	ver, err := h.DB.GetPackageVersion(pkg.ID, body.Version)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	if ver == nil || ver.DeletedAt != nil {
		jsonError(w, "version not found", http.StatusNotFound)
		return
	}
	u := serverauth.GetUser(r)
	if err := h.DB.RecordDeployment(pkg.ID, body.Environment, ver.ID, u.ID, packageAudit(r, pkg, nil)); err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	jsonOK(w, db.Deployment{Environment: body.Environment, Version: ver.Version, RecordedAt: time.Now().UTC()})
}

// ListDeployments handles GET /api/v1/packages/{org}/{name}/deployments.
func (h *PackageHandler) ListDeployments(w http.ResponseWriter, r *http.Request) {
	_, pkg, ok := h.visiblePackage(w, r)
	if !ok {
		return
	}
	list, err := h.DB.ListDeployments(pkg.ID)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	if list == nil {
		list = []db.Deployment{}
	}
	jsonOK(w, list)
}

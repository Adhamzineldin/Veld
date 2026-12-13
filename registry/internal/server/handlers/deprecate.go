package handlers

import (
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"sort"
	"strings"
	"time"

	serverauth "github.com/Adhamzineldin/Veld/registry/internal/server/auth"
	"github.com/Adhamzineldin/Veld/registry/internal/server/db"
	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

// maxDeprecationMessage bounds the message shown with a deprecated version.
const maxDeprecationMessage = 500

// DeprecateRange handles POST /api/v1/packages/{org}/{name}/deprecate. The body
// is {"range": "<2.0.0", "message": "...", "sunset": "2027-06-01T00:00:00Z"};
// the range and message are required, the sunset (RFC 3339) optional. Every
// live version in the range is deprecated. Nothing is deprecated on its own:
// this runs only when an owner or admin asks.
func (h *PackageHandler) DeprecateRange(w http.ResponseWriter, r *http.Request) {
	pkg, ok := h.managedPackage(w, r, serverauth.RoleAdmin, "forbidden")
	if !ok {
		return
	}
	var body struct {
		Range   string `json:"range"`
		Message string `json:"message"`
		Sunset  string `json:"sunset"`
	}
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		jsonError(w, "invalid request body", http.StatusBadRequest)
		return
	}
	rng, err := models.ParseRange(body.Range)
	if err != nil {
		jsonError(w, err.Error(), http.StatusBadRequest)
		return
	}
	message := strings.TrimSpace(body.Message)
	if message == "" || len(message) > maxDeprecationMessage {
		jsonError(w, "a deprecation needs a message of 1 to 500 characters", http.StatusBadRequest)
		return
	}
	sunset, err := parseSunset(body.Sunset)
	if err != nil {
		jsonError(w, err.Error(), http.StatusBadRequest)
		return
	}
	versions, err := h.DB.ListPackageVersions(pkg.ID)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	matched := matchingVersions(versions, rng)
	if err := h.DB.DeprecateVersions(pkg.ID, matched, message, sunset, rangeAudit(r, pkg, body.Range)); err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	jsonOK(w, map[string]interface{}{"versions": matched, "count": len(matched)})
}

// parseSunset reads the optional sunset date. An empty text means none.
func parseSunset(text string) (*time.Time, error) {
	if text == "" {
		return nil, nil
	}
	t, err := time.Parse(time.RFC3339, text)
	if err != nil {
		return nil, errors.New("sunset must be an RFC 3339 date and time")
	}
	t = t.UTC()
	return &t, nil
}

// matchingVersions returns the live version numbers in rng, lowest first.
func matchingVersions(versions []*models.PackageVersion, rng models.Range) []string {
	out := make([]string, 0, len(versions))
	for _, v := range versions {
		if rng.Matches(v.Version) {
			out = append(out, v.Version)
		}
	}
	sort.Slice(out, func(i, j int) bool { return models.CompareSemver(out[i], out[j]) < 0 })
	return out
}

// rangeAudit is the audit entry of a range deprecation: the target is the
// package, and the range the caller asked for goes into each row's detail.
func rangeAudit(r *http.Request, pkg *models.Package, rng string) db.AuditEntry {
	ev := versionAudit(r, pkg, "", map[string]any{"range": rng})
	ev.Target = fmt.Sprintf("@%s/%s", r.PathValue("org"), pkg.Name)
	return ev
}

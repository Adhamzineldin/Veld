package handlers

import (
	"net/http"
	"sort"

	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

// dependentView is one entry of GET .../dependents.
type dependentView struct {
	Package string `json:"package"`
	Version string `json:"version"`
	Range   string `json:"range"`
	Yanked  bool   `json:"yanked"`
}

// ListDependents handles GET /api/v1/packages/{org}/{name}/dependents: the
// live versions of other packages that depend on this one. A dependent the
// caller cannot see is left out, exactly as if it did not exist.
func (h *PackageHandler) ListDependents(w http.ResponseWriter, r *http.Request) {
	org, pkg, ok := h.visiblePackage(w, r)
	if !ok {
		return
	}
	rows, err := h.DB.ListDependents("@" + org.Name + "/" + pkg.Name)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	out := []dependentView{}
	for _, row := range rows {
		viewer := &models.Package{Visibility: row.Visibility}
		if !canSee(r, h.DB, row.OrgID, viewer) {
			continue
		}
		out = append(out, dependentView{
			Package: "@" + row.OrgName + "/" + row.Name,
			Version: row.Version,
			Range:   row.Range,
			Yanked:  row.Yanked,
		})
	}
	sortDependents(out)
	jsonOK(w, out)
}

// sortDependents orders by package name, then by version, lowest first.
func sortDependents(out []dependentView) {
	sort.SliceStable(out, func(i, j int) bool {
		if out[i].Package != out[j].Package {
			return out[i].Package < out[j].Package
		}
		return models.CompareSemver(out[i].Version, out[j].Version) < 0
	})
}

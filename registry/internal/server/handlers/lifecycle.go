package handlers

import (
	"fmt"
	"net/http"

	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

// setLifecycleHeaders tells a client about the version it is downloading:
// X-Veld-Latest names the newest version it should move to. A deprecated
// version also gets Deprecation, its Sunset date when one is set, and a Link
// to the successor. The headers are advice; the download is never refused.
func (h *PackageHandler) setLifecycleHeaders(w http.ResponseWriter, orgName string, pkgName string, ver *models.PackageVersion) error {
	versions, err := h.DB.ListPackageVersions(ver.PackageID)
	if err != nil {
		return err
	}
	presentVersions(versions)
	latest := models.LatestStable(versions)
	if latest != nil {
		w.Header().Set("X-Veld-Latest", latest.Version)
	}
	if ver.Deprecated == "" {
		return nil
	}
	w.Header().Set("Deprecation", "true")
	if ver.SunsetAt != nil {
		w.Header().Set("Sunset", ver.SunsetAt.UTC().Format(http.TimeFormat))
	}
	if latest != nil && latest.Version != ver.Version {
		w.Header().Set("Link", fmt.Sprintf(`</api/v1/packages/%s/%s/%s/download>; rel="successor-version"`,
			orgName, pkgName, latest.Version))
	}
	return nil
}

// setLatestHeader names the newest stable version in a listing.
func setLatestHeader(w http.ResponseWriter, versions []*models.PackageVersion) {
	if latest := models.LatestStable(versions); latest != nil {
		w.Header().Set("X-Veld-Latest", latest.Version)
	}
}

package handlers

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"mime/multipart"
	"net/http"
	"time"

	serverauth "github.com/Adhamzineldin/Veld/registry/internal/server/auth"
	"github.com/Adhamzineldin/Veld/registry/internal/server/db"
	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
	"github.com/Adhamzineldin/Veld/registry/internal/server/storage"
)

// PackageHandler handles package and version endpoints.
type PackageHandler struct {
	DB      *db.DB
	Storage storage.Backend
	Limits  Limits // what one upload may be; see DefaultLimits
	// RequireVerifiedEmail refuses publishing by an unverified user. It is
	// set only when email is configured: without email there is no way to verify.
	RequireVerifiedEmail bool
	// OrgQuotaBytes caps the tarball bytes one organization may hold; 0 means no quota.
	OrgQuotaBytes int64
	Throttle      *Throttle
}

// ListPackages handles GET /api/v1/packages
func (h *PackageHandler) ListPackages(w http.ResponseWriter, r *http.Request) {
	search := r.URL.Query().Get("q")
	userID, orgID := packageViewer(r)
	pkgs, err := h.DB.ListPackages(search, userID, orgID)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	if pkgs == nil {
		pkgs = []*models.Package{}
	}
	jsonOK(w, pkgs)
}

// GetPackage handles GET /api/v1/packages/{org}/{name}
func (h *PackageHandler) GetPackage(w http.ResponseWriter, r *http.Request) {
	_, pkg, ok := h.visiblePackage(w, r)
	if !ok {
		return
	}
	versions, err := h.DB.ListPackageVersions(pkg.ID)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	if versions == nil {
		versions = []*models.PackageVersion{}
	}
	fillDependencies(versions)
	jsonOK(w, map[string]interface{}{
		"package":  pkg,
		"versions": versions,
	})
}

// ListVersions handles GET /api/v1/packages/{org}/{name}/versions
func (h *PackageHandler) ListVersions(w http.ResponseWriter, r *http.Request) {
	_, pkg, ok := h.visiblePackage(w, r)
	if !ok {
		return
	}
	versions, err := h.DB.ListPackageVersions(pkg.ID)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	if versions == nil {
		versions = []*models.PackageVersion{}
	}
	fillDependencies(versions)
	jsonOK(w, versions)
}

// Publish handles POST /api/v1/packages (multipart: manifest JSON + tarball file)
func (h *PackageHandler) Publish(w http.ResponseWriter, r *http.Request) {
	u, manifest, file, ok := h.parsePublish(w, r)
	if !ok {
		return
	}
	defer file.Close()
	uploaded, validated, ok := h.checkUpload(w, file, manifest)
	if !ok {
		return
	}
	manifest.Dependencies = validated.Dependencies

	org, ok := publishOrg(w, r, h.DB, u, manifest.OrgName)
	if !ok {
		return
	}
	pkg, ok := h.preparePackage(w, org, u, manifest, uploaded)
	if !ok {
		return
	}

	// Every upload writes its own file (the version id is in the key), so a
	// concurrent publish of the same version can never overwrite or delete
	// the file of the one that wins the insert.
	versionID := serverauth.GenerateID()
	tarballKey := fmt.Sprintf("%s/%s/%s-%s.tar.gz", org.Name, manifest.PkgName, manifest.Version, versionID)
	sha, size, ok := h.storeUpload(w, file, tarballKey)
	if !ok {
		return
	}

	manifestJSON, _ := json.Marshal(manifest)
	pv := &models.PackageVersion{
		ID:          versionID,
		PackageID:   pkg.ID,
		Version:     manifest.Version,
		TarballKey:  tarballKey,
		TarballSHA:  sha,
		TarballSize: size,
		Manifest:    string(manifestJSON),
		PublishedBy: u.ID,
		PublishedAt: time.Now().UTC(),
	}
	audit := db.AuditEntry{ActorID: u.ID, OrgID: org.ID, IP: clientIP(r),
		Target: fmt.Sprintf("@%s/%s@%s", org.Name, pkg.Name, manifest.Version),
		Detail: map[string]any{"size": size, "sha256": sha}}
	if !h.recordVersion(w, pv, org.ID, audit) {
		return
	}

	jsonCreated(w, map[string]interface{}{
		"package": fmt.Sprintf("@%s/%s", org.Name, pkg.Name),
		"version": pv.Version,
		"size":    size,
		"sha256":  sha,
	})
}

// parsePublish checks the caller and the multipart form, and reads the
// manifest and the tarball part. On refusal it has written the response.
// The caller closes the returned file.
func (h *PackageHandler) parsePublish(w http.ResponseWriter, r *http.Request) (*models.User, *models.PublishRequest, multipart.File, bool) {
	u := serverauth.GetUser(r)
	if u == nil {
		jsonError(w, "unauthorized", http.StatusUnauthorized)
		return nil, nil, nil, false
	}
	if !serverauth.TokenHasScope(r, serverauth.ScopeWrite) {
		jsonError(w, "token missing 'write' scope", http.StatusForbidden)
		return nil, nil, nil, false
	}
	if tok := serverauth.GetToken(r); tok != nil && !h.Throttle.take(w, "publish|"+tok.ID, h.Throttle.Limits.PublishRule()) {
		return nil, nil, nil, false
	}
	if h.RequireVerifiedEmail && !u.EmailVerified {
		jsonError(w, "verify your email before publishing", http.StatusForbidden)
		return nil, nil, nil, false
	}

	// The form may carry 1 MB of field overhead on top of the tarball.
	r.Body = http.MaxBytesReader(w, r.Body, h.Limits.UploadBytes+(1<<20))
	if err := r.ParseMultipartForm(h.Limits.UploadBytes); err != nil {
		jsonError(w, "invalid multipart form", http.StatusBadRequest)
		return nil, nil, nil, false
	}

	var manifest models.PublishRequest
	if err := json.Unmarshal([]byte(r.FormValue("manifest")), &manifest); err != nil {
		jsonError(w, "invalid manifest JSON", http.StatusBadRequest)
		return nil, nil, nil, false
	}
	if manifest.OrgName == "" || manifest.PkgName == "" || manifest.Version == "" {
		jsonError(w, "manifest must include org, name, version", http.StatusBadRequest)
		return nil, nil, nil, false
	}
	if err := ValidateNames(manifest.OrgName, manifest.PkgName, manifest.Version); err != nil {
		jsonError(w, err.Error(), http.StatusBadRequest)
		return nil, nil, nil, false
	}

	file, _, err := r.FormFile("tarball")
	if err != nil {
		jsonError(w, "tarball file is required", http.StatusBadRequest)
		return nil, nil, nil, false
	}
	return u, &manifest, file, true
}

// publishOrg finds the organization of the publish and checks that the caller
// may publish into it: the token must cover it and the caller must be an owner
// or admin. On refusal it has written the response.
func publishOrg(w http.ResponseWriter, r *http.Request, database *db.DB, u *models.User, orgName string) (*models.Org, bool) {
	org, err := database.GetOrgByName(orgName)
	if err != nil || org == nil || !serverauth.TokenAllowsOrg(r, org.ID) {
		jsonError(w, fmt.Sprintf("org @%s not found", orgName), http.StatusNotFound)
		return nil, false
	}
	member, err := database.GetOrgMember(org.ID, u.ID)
	if err != nil || member == nil || !serverauth.Role(member.Role).AtLeast(serverauth.RoleAdmin) {
		jsonError(w, "you need owner or admin role to publish", http.StatusForbidden)
		return nil, false
	}
	return org, true
}

// preparePackage returns the package the version goes into, creating it on the
// first publish. It refuses a version that already exists (409) before the
// quota check (403), and the quota before anything is created.
func (h *PackageHandler) preparePackage(w http.ResponseWriter, org *models.Org, u *models.User, manifest *models.PublishRequest, uploaded int64) (*models.Package, bool) {
	pkg, err := h.DB.GetPackage(org.ID, manifest.PkgName)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return nil, false
	}
	if pkg != nil && refuseExistingVersion(w, h.DB, pkg.ID, manifest.Version) {
		return nil, false
	}

	// Refuse before anything is stored when the upload cannot fit; the insert
	// below repeats the check under a lock, which is the one that decides.
	if err := h.checkQuota(org.ID, uploaded); err != nil {
		writeQuotaError(w, err)
		return nil, false
	}
	if pkg == nil {
		return h.createPackage(w, org, u, manifest.PkgName)
	}
	return pkg, true
}

// recordVersion inserts the version within the organization's quota. On
// failure it removes the uploaded tarball and writes the response; it reports
// whether the version was recorded.
func (h *PackageHandler) recordVersion(w http.ResponseWriter, pv *models.PackageVersion, orgID string, audit db.AuditEntry) bool {
	err := h.DB.CreatePackageVersionWithinQuota(pv, orgID, h.OrgQuotaBytes, audit)
	if err == nil {
		return true
	}
	if delErr := h.Storage.Delete(pv.TarballKey); delErr != nil {
		log.Printf("publish: could not remove unused upload %s: %v", pv.TarballKey, delErr)
	}
	if db.IsUniqueViolation(err) {
		jsonError(w, fmt.Sprintf("version %s already published", pv.Version), http.StatusConflict)
		return false
	}
	var quota *db.QuotaError
	if errors.As(err, &quota) {
		writeQuotaError(w, err)
		return false
	}
	jsonError(w, "server error", http.StatusInternalServerError)
	return false
}

// checkUpload measures the tarball against the upload limit, validates it, and
// rewinds it for storing. It returns the uploaded size and the validated
// manifest. On refusal it has written the response and ok is false.
func (h *PackageHandler) checkUpload(w http.ResponseWriter, file io.ReadSeeker, manifest *models.PublishRequest) (int64, *PackageManifest, bool) {
	uploaded, err := file.Seek(0, io.SeekEnd)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return 0, nil, false
	}
	if uploaded > h.Limits.UploadBytes {
		jsonError(w, fmt.Sprintf("tarball is larger than the %d-byte upload limit", h.Limits.UploadBytes), http.StatusBadRequest)
		return 0, nil, false
	}
	if _, err := file.Seek(0, io.SeekStart); err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return 0, nil, false
	}
	validated, err := ValidatePackage(manifest.OrgName, manifest.PkgName, manifest.Version, file, h.Limits)
	if err != nil {
		jsonError(w, "invalid package: "+err.Error(), http.StatusUnprocessableEntity)
		return 0, nil, false
	}
	if _, err := file.Seek(0, io.SeekStart); err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return 0, nil, false
	}
	return uploaded, validated, true
}

// createPackage creates the package record on its first publish. A concurrent
// first publish may have created it already, in which case that row is used.
func (h *PackageHandler) createPackage(w http.ResponseWriter, org *models.Org, u *models.User, name string) (*models.Package, bool) {
	pkg := &models.Package{
		ID:         serverauth.GenerateID(),
		OrgID:      org.ID,
		OrgName:    org.Name,
		Name:       name,
		Visibility: org.DefaultVisibility,
		CreatedBy:  u.ID,
		CreatedAt:  time.Now().UTC(),
	}
	err := h.DB.CreatePackage(pkg)
	if err == nil {
		return pkg, true
	}
	if !db.IsUniqueViolation(err) {
		jsonError(w, "server error", http.StatusInternalServerError)
		return nil, false
	}
	existing, err := h.DB.GetPackage(org.ID, name)
	if err != nil || existing == nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return nil, false
	}
	return existing, true
}

// storeUpload streams the tarball to storage under key while hashing it. It
// returns the sha256 in hex and the stored size. On failure it has written the response.
func (h *PackageHandler) storeUpload(w http.ResponseWriter, file io.Reader, key string) (string, int64, bool) {
	hasher := sha256.New()
	pr, pw := io.Pipe()
	errCh := make(chan error, 1)
	var size int64

	go func() {
		n, err := h.Storage.Put(key, pr)
		size = n
		pr.CloseWithError(err)
		errCh <- err
	}()

	mw := io.MultiWriter(pw, hasher)
	if _, err := io.Copy(mw, file); err != nil {
		pw.CloseWithError(err)
		jsonError(w, "upload error", http.StatusInternalServerError)
		return "", 0, false
	}
	pw.Close()
	if err := <-errCh; err != nil {
		jsonError(w, "storage error", http.StatusInternalServerError)
		return "", 0, false
	}
	return hex.EncodeToString(hasher.Sum(nil)), size, true
}

// refuseExistingVersion answers 409 when the version is already published or
// was published and deleted (version numbers are never reused). It reports
// whether it wrote the response, which is also the case when the lookup fails.
func refuseExistingVersion(w http.ResponseWriter, database *db.DB, pkgID, version string) bool {
	existing, err := database.GetPackageVersion(pkgID, version)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return true
	}
	if existing == nil {
		return false
	}
	msg := fmt.Sprintf("version %s already published", version)
	if existing.DeletedAt != nil {
		msg = fmt.Sprintf("version %s was published and deleted; version numbers are never reused", version)
	}
	jsonError(w, msg, http.StatusConflict)
	return true
}

// Download handles GET /api/v1/packages/{org}/{name}/{version}/download
func (h *PackageHandler) Download(w http.ResponseWriter, r *http.Request) {
	_, pkg, ok := h.visiblePackage(w, r)
	if !ok {
		return
	}

	ver, err := h.DB.GetPackageVersion(pkg.ID, r.PathValue("version"))
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	if ver == nil {
		jsonError(w, "version not found", http.StatusNotFound)
		return
	}
	if ver.DeletedAt != nil {
		jsonError(w, "version was deleted", http.StatusGone)
		return
	}

	rc, err := h.Storage.Get(ver.TarballKey)
	if err != nil {
		jsonError(w, "file not found in storage", http.StatusNotFound)
		return
	}
	defer rc.Close()

	w.Header().Set("Content-Type", "application/gzip")
	w.Header().Set("Content-Disposition", fmt.Sprintf(`attachment; filename="%s-%s.tar.gz"`, pkg.Name, ver.Version))
	w.Header().Set("X-Veld-SHA256", ver.TarballSHA)
	w.Header().Set("X-Veld-Size", fmt.Sprintf("%d", ver.TarballSize))
	if _, err := io.Copy(w, rc); err != nil {
		// Headers are sent; the client sees a short body and its sha256 check fails.
		log.Printf("download: %s@%s cut off: %v", pkg.Name, ver.Version, err)
	}
}

// DeprecateVersion handles POST /api/v1/packages/{org}/{name}/{version}/deprecate
func (h *PackageHandler) DeprecateVersion(w http.ResponseWriter, r *http.Request) {
	pkg, ok := h.managedPackage(w, r, serverauth.RoleAdmin, "forbidden")
	if !ok {
		return
	}
	var body struct {
		Message string `json:"message"`
	}
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		jsonError(w, "invalid request body", http.StatusBadRequest)
		return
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
	if err := h.DB.DeprecatePackageVersion(pkg.ID, ver.Version, body.Message,
		versionAudit(r, pkg, ver.Version, map[string]any{"message": body.Message})); err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	jsonOK(w, map[string]string{"message": "deprecated"})
}

// managedPackage resolves {org} and {name} for a route that changes a
// package: the caller must hold at least minRole in the org, through a
// credential allowed on it. It answers the error itself and returns ok=false
// when the request must stop; a database failure is a 500, never a 404.
func (h *PackageHandler) managedPackage(w http.ResponseWriter, r *http.Request, minRole serverauth.Role, forbidden string) (*models.Package, bool) {
	u := serverauth.GetUser(r)
	if u == nil {
		jsonError(w, "unauthorized", http.StatusUnauthorized)
		return nil, false
	}
	org, err := h.DB.GetOrgByName(r.PathValue("org"))
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return nil, false
	}
	if org == nil || !serverauth.TokenAllowsOrg(r, org.ID) {
		jsonError(w, "not found", http.StatusNotFound)
		return nil, false
	}
	m, err := h.DB.GetOrgMember(org.ID, u.ID)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return nil, false
	}
	if m == nil || !serverauth.Role(m.Role).AtLeast(minRole) {
		jsonError(w, forbidden, http.StatusForbidden)
		return nil, false
	}
	pkg, err := h.DB.GetPackage(org.ID, r.PathValue("name"))
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return nil, false
	}
	if pkg == nil {
		jsonError(w, "not found", http.StatusNotFound)
		return nil, false
	}
	return pkg, true
}

// DeleteVersion handles DELETE /api/v1/packages/{org}/{name}/{version}
func (h *PackageHandler) DeleteVersion(w http.ResponseWriter, r *http.Request) {
	pkg, ok := h.managedPackage(w, r, serverauth.RoleOwner, "only owners can unpublish versions")
	if !ok {
		return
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
	// Tombstone first: once the row is marked, nothing serves the file, so a
	// failed file removal only leaves an orphan on disk, never a broken version.
	deleted, err := h.DB.DeletePackageVersion(pkg.ID, ver.Version, versionAudit(r, pkg, ver.Version, nil))
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	if !deleted { // a concurrent delete got there first
		jsonError(w, "version not found", http.StatusNotFound)
		return
	}
	if err := h.Storage.Delete(ver.TarballKey); err != nil {
		log.Printf("delete: version %s is deleted but its file %s was not removed: %v", ver.Version, ver.TarballKey, err)
	}
	jsonNoContent(w)
}

func fillDependencies(versions []*models.PackageVersion) {
	for _, v := range versions {
		v.FillDependencies()
	}
}

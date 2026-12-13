package handlers

import (
	"crypto/sha256"
	"database/sql"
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
	"github.com/Adhamzineldin/Veld/registry/internal/server/blobs"
	"github.com/Adhamzineldin/Veld/registry/internal/server/db"
	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

// PackageHandler handles package and version endpoints.
type PackageHandler struct {
	DB    *db.DB
	Blobs *blobs.Store
}

// errVersionExists means the version was published, or deleted, before this
// upload could be recorded.
var errVersionExists = errors.New("version already exists")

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
	u := serverauth.GetUser(r)
	if u == nil {
		jsonError(w, "unauthorized", http.StatusUnauthorized)
		return
	}
	if !serverauth.TokenHasScope(r, serverauth.ScopeWrite) {
		jsonError(w, "token missing 'write' scope", http.StatusForbidden)
		return
	}

	r.Body = http.MaxBytesReader(w, r.Body, maxUploadBytes+(1<<20))
	if err := r.ParseMultipartForm(maxUploadBytes); err != nil {
		jsonError(w, "invalid multipart form", http.StatusBadRequest)
		return
	}

	// Parse manifest
	var manifest models.PublishRequest
	if err := json.Unmarshal([]byte(r.FormValue("manifest")), &manifest); err != nil {
		jsonError(w, "invalid manifest JSON", http.StatusBadRequest)
		return
	}
	if manifest.OrgName == "" || manifest.PkgName == "" || manifest.Version == "" {
		jsonError(w, "manifest must include org, name, version", http.StatusBadRequest)
		return
	}

	if err := ValidateNames(manifest.OrgName, manifest.PkgName, manifest.Version); err != nil {
		jsonError(w, err.Error(), http.StatusBadRequest)
		return
	}

	// Read the tarball and validate the v2 manifest (the package is otherwise opaque).
	file, _, err := r.FormFile("tarball")
	if err != nil {
		jsonError(w, "tarball file is required", http.StatusBadRequest)
		return
	}
	defer file.Close()
	validated, err := ValidatePackage(manifest.OrgName, manifest.PkgName, manifest.Version, file)
	if err != nil {
		jsonError(w, "invalid package: "+err.Error(), http.StatusUnprocessableEntity)
		return
	}
	manifest.Dependencies = validated.Dependencies
	if _, err := file.Seek(0, io.SeekStart); err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}

	// Lookup org + check membership
	org, err := h.DB.GetOrgByName(manifest.OrgName)
	if err != nil || org == nil || !serverauth.TokenAllowsOrg(r, org.ID) {
		jsonError(w, fmt.Sprintf("org @%s not found", manifest.OrgName), http.StatusNotFound)
		return
	}
	member, err := h.DB.GetOrgMember(org.ID, u.ID)
	if err != nil || member == nil || !serverauth.Role(member.Role).AtLeast(serverauth.RoleAdmin) {
		jsonError(w, "you need owner or admin role to publish", http.StatusForbidden)
		return
	}

	// Get or create package record
	pkg, err := h.DB.GetPackage(org.ID, manifest.PkgName)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	if pkg == nil {
		pkg = &models.Package{
			ID:         serverauth.GenerateID(),
			OrgID:      org.ID,
			OrgName:    org.Name,
			Name:       manifest.PkgName,
			Visibility: "public",
			CreatedBy:  u.ID,
			CreatedAt:  time.Now().UTC(),
		}
		if err := h.DB.CreatePackage(pkg); err != nil {
			// A concurrent first publish created it: use that row.
			if !db.IsUniqueViolation(err) {
				jsonError(w, "server error", http.StatusInternalServerError)
				return
			}
			if pkg, err = h.DB.GetPackage(org.ID, manifest.PkgName); err != nil || pkg == nil {
				jsonError(w, "server error", http.StatusInternalServerError)
				return
			}
		}
	}

	// A fast answer for the common case; the UNIQUE (package_id, version)
	// constraint at the insert below is what decides a race.
	existing, err := h.DB.GetPackageVersion(pkg.ID, manifest.Version)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	if existing != nil {
		msg := fmt.Sprintf("version %s already published", manifest.Version)
		if existing.DeletedAt != nil {
			msg = fmt.Sprintf("version %s was published and deleted; version numbers are never reused", manifest.Version)
		}
		jsonError(w, msg, http.StatusConflict)
		return
	}

	pv, err := h.commitVersion(file, pkg, manifest, u.ID)
	if errors.Is(err, errVersionExists) {
		jsonError(w, fmt.Sprintf("version %s already published", manifest.Version), http.StatusConflict)
		return
	}
	if err != nil {
		log.Printf("publish %s/%s@%s: %v", org.Name, pkg.Name, manifest.Version, err)
		jsonError(w, "storage error", http.StatusInternalServerError)
		return
	}

	jsonCreated(w, map[string]interface{}{
		"package": fmt.Sprintf("@%s/%s", org.Name, pkg.Name),
		"version": pv.Version,
		"size":    pv.TarballSize,
		"sha256":  pv.TarballSHA,
	})
}

// commitVersion stores the upload under its sha256 blob key and records the
// version in the same locked transaction. Identical bytes share one blob.
func (h *PackageHandler) commitVersion(file multipart.File, pkg *models.Package, manifest models.PublishRequest, publisherID string) (*models.PackageVersion, error) {
	sha, size, err := digestUpload(file)
	if err != nil {
		return nil, err
	}
	key, err := blobs.Key(sha)
	if err != nil {
		return nil, err
	}
	manifestJSON, err := json.Marshal(manifest)
	if err != nil {
		return nil, err
	}
	pv := &models.PackageVersion{
		ID:          serverauth.GenerateID(),
		PackageID:   pkg.ID,
		Version:     manifest.Version,
		TarballKey:  key,
		TarballSHA:  sha,
		TarballSize: size,
		Manifest:    string(manifestJSON),
		PublishedBy: publisherID,
		PublishedAt: time.Now().UTC(),
	}
	err = h.Blobs.Commit(key, sha, func() (io.ReadCloser, error) { return rewind(file) },
		func(tx *sql.Tx) error { return h.DB.InsertPackageVersionTx(tx, pv) })
	if db.IsUniqueViolation(err) {
		return nil, errVersionExists
	}
	if err != nil {
		return nil, err
	}
	return pv, nil
}

// digestUpload returns the sha256 hex digest and byte size of the upload.
func digestUpload(file multipart.File) (string, int64, error) {
	if _, err := file.Seek(0, io.SeekStart); err != nil {
		return "", 0, err
	}
	h := sha256.New()
	n, err := io.Copy(h, file)
	if err != nil {
		return "", 0, err
	}
	return hex.EncodeToString(h.Sum(nil)), n, nil
}

// rewind returns the upload from its first byte.
func rewind(file multipart.File) (io.ReadCloser, error) {
	if _, err := file.Seek(0, io.SeekStart); err != nil {
		return nil, err
	}
	return io.NopCloser(file), nil
}

// readTarball returns the verified tarball of ver. A migration can move the
// file after the row was read and before the file is read, so a file that is
// missing is looked up once more under the key the row has now. refetch reads
// the row again; the result is ErrNotFound when the key did not change or the
// version was deleted meanwhile.
func readTarball(ver *models.PackageVersion, refetch func() (*models.PackageVersion, error), store *blobs.Store) ([]byte, error) {
	data, err := store.Read(ver.TarballKey, ver.TarballSHA, ver.TarballSize)
	if !errors.Is(err, blobs.ErrNotFound) {
		return data, err
	}
	fresh, err := refetch()
	if err != nil {
		return nil, err
	}
	if fresh == nil || fresh.DeletedAt != nil || fresh.TarballKey == ver.TarballKey {
		return nil, blobs.ErrNotFound
	}
	return store.Read(fresh.TarballKey, fresh.TarballSHA, fresh.TarballSize)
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

	// The blob is verified against the recorded sha256 before any byte is
	// sent: a corrupt file is a 500, never the corrupt bytes.
	data, err := readTarball(ver, func() (*models.PackageVersion, error) {
		return h.DB.GetPackageVersion(pkg.ID, ver.Version)
	}, h.Blobs)
	if errors.Is(err, blobs.ErrNotFound) {
		jsonError(w, "file not found in storage", http.StatusNotFound)
		return
	}
	if err != nil {
		log.Printf("download: %s@%s: %v", pkg.Name, ver.Version, err)
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}

	w.Header().Set("Content-Type", "application/gzip")
	w.Header().Set("Content-Disposition", fmt.Sprintf(`attachment; filename="%s-%s.tar.gz"`, pkg.Name, ver.Version))
	w.Header().Set("X-Veld-SHA256", ver.TarballSHA)
	w.Header().Set("X-Veld-Size", fmt.Sprintf("%d", ver.TarballSize))
	if _, err := w.Write(data); err != nil {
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
	if err := h.DB.DeprecatePackageVersion(pkg.ID, ver.Version, body.Message); err != nil {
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
	// The tombstone commits first. The blob it retired is then released under
	// that blob's lock, which recounts live references before removing the
	// file. A publish of the same bytes takes the same lock, so it cannot slip
	// in between the count and the removal. A failed removal leaves an orphan,
	// never a broken version.
	var deleted bool
	err = h.Blobs.Retire(ver.TarballKey, func(tx *sql.Tx) (string, error) {
		key, ok, merr := h.DB.TombstonePackageVersionTx(tx, pkg.ID, ver.Version)
		deleted = ok
		return key, merr
	})
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	if !deleted { // a concurrent delete got there first
		jsonError(w, "version not found", http.StatusNotFound)
		return
	}
	jsonNoContent(w)
}

func fillDependencies(versions []*models.PackageVersion) {
	for _, v := range versions {
		v.FillDependencies()
	}
}

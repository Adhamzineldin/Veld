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
	"strings"
	"time"

	serverauth "github.com/Adhamzineldin/Veld/registry/internal/server/auth"
	"github.com/Adhamzineldin/Veld/registry/internal/server/blobs"
	"github.com/Adhamzineldin/Veld/registry/internal/server/db"
	"github.com/Adhamzineldin/Veld/registry/internal/server/email"
	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

// PackageHandler handles package and version endpoints.
type PackageHandler struct {
	DB     *db.DB
	Blobs  *blobs.Store
	Limits Limits // what one upload may be; see DefaultLimits
	// RequireVerifiedEmail refuses publishing by an unverified user. It is
	// set only when email is configured: without email there is no way to verify.
	RequireVerifiedEmail bool
	// OrgQuotaBytes caps the tarball bytes one organization may hold; 0 means no quota.
	OrgQuotaBytes int64
	Throttle      *Throttle
	// Email is the SMTP setting used for deprecation notices to dependents' owners;
	// when it is not enabled no notice is sent.
	Email email.Config
	// EnforceVersionCheck refuses a publish whose breaking change has no major
	// version bump. Off, such a publish is stored and reported with a warning.
	EnforceVersionCheck bool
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
	presentVersions(versions)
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
	presentVersions(versions)
	setLatestHeader(w, versions)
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
	pkg, isNew, ok := h.preparePackage(w, org, u, manifest, uploaded)
	if !ok {
		return
	}

	// The check runs before anything is stored: an enforced refusal leaves no blob.
	outcome, ok := h.checkPublish(w, pkg, validated, manifest.Version)
	if !ok {
		return
	}

	audit := db.AuditEntry{ActorID: u.ID, OrgID: org.ID, IP: clientIP(r),
		Target: fmt.Sprintf("@%s/%s@%s", org.Name, pkg.Name, manifest.Version)}
	pv, err := h.commitVersion(file, publishCommit{
		Org: org, Pkg: pkg, NewPackage: isNew, Manifest: manifest, Validated: validated,
		Outcome: outcome, PublisherID: u.ID, Audit: audit,
	})
	if err != nil {
		h.writePublishError(w, org, pkg, manifest.Version, err)
		return
	}

	jsonCreated(w, publishResponse(org.Name, pkg.Name, pv, pv.TarballSize, pv.TarballSHA, outcome))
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

// preparePackage returns the package the version goes into. On a first publish
// it returns a package that is not stored yet (isNew): the row is written in the
// publish transaction, so a failed publish leaves no empty package. It refuses a
// version that already exists (409) before the quota check (403).
func (h *PackageHandler) preparePackage(w http.ResponseWriter, org *models.Org, u *models.User, manifest *models.PublishRequest, uploaded int64) (*models.Package, bool, bool) {
	pkg, err := h.DB.GetPackage(org.ID, manifest.PkgName)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return nil, false, false
	}
	if pkg != nil && refuseExistingVersion(w, h.DB, pkg.ID, manifest.Version) {
		return nil, false, false
	}

	// Refuse before anything is stored when the upload cannot fit; the insert
	// below repeats the check under a lock, which is the one that decides.
	if err := h.checkQuota(org.ID, uploaded); err != nil {
		writeQuotaError(w, err)
		return nil, false, false
	}
	if pkg == nil {
		return newPackage(org, u, manifest.PkgName), true, true
	}
	return pkg, false, true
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

// newPackage builds the record of a package on its first publish. It is stored by
// the publish transaction (CreatePackageAndVersionWithinQuotaTx), which uses an
// existing row instead when a concurrent first publish committed it already.
func newPackage(org *models.Org, u *models.User, name string) *models.Package {
	return &models.Package{
		ID:         serverauth.GenerateID(),
		OrgID:      org.ID,
		OrgName:    org.Name,
		Name:       name,
		Visibility: org.DefaultVisibility,
		CreatedBy:  u.ID,
		CreatedAt:  time.Now().UTC(),
	}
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

// publishCommit is everything commitVersion needs besides the upload itself:
// where the version goes, the validated manifest (service metadata and
// dependency edges), the check outcome, and who publishes.
type publishCommit struct {
	Org         *models.Org
	Pkg         *models.Package
	NewPackage  bool // Pkg is not stored yet: the transaction creates it
	Manifest    *models.PublishRequest
	Validated   *PackageManifest
	Outcome     checkOutcome
	PublisherID string
	Audit       db.AuditEntry
}

// commitVersion stores the upload under its sha256 blob key and, in the same
// transaction that holds the blob's lock, checks the organization quota,
// inserts the version (with its service metadata, check result and dependency
// edges) and writes the publish audit row. If any step fails, the
// transaction rolls back (no version row, no audit row) and the blob is removed
// again unless another live version uses it. Identical bytes share one blob.
// The quota counts every live version's size, so two versions with identical
// bytes count twice even though one file is stored.
func (h *PackageHandler) commitVersion(file multipart.File, c publishCommit) (*models.PackageVersion, error) {
	org, pkg, manifest, audit := c.Org, c.Pkg, c.Manifest, c.Audit
	sha, size, err := digestUpload(file)
	if err != nil {
		return nil, err
	}
	key, err := blobs.Key(sha)
	if err != nil {
		return nil, err
	}
	// The client's free-form manifest text is never stored or served: the version
	// keeps only what the registry validated (the dependencies, set above).
	manifest.Manifest = ""
	manifestJSON, err := json.Marshal(manifest)
	if err != nil {
		return nil, err
	}
	pv := &models.PackageVersion{
		ID:           serverauth.GenerateID(),
		PackageID:    pkg.ID,
		Version:      manifest.Version,
		TarballKey:   key,
		TarballSHA:   sha,
		TarballSize:  size,
		Manifest:     string(manifestJSON),
		PublishedBy:  c.PublisherID,
		PublishedAt:  time.Now().UTC(),
		Kind:         kindOf(c.Validated),
		Consumes:     consumesOf(c.Validated),
		Dependencies: c.Validated.Dependencies,
	}
	c.Outcome.applyTo(pv)
	audit.Detail = map[string]any{"size": size, "sha256": sha}
	err = h.Blobs.Commit(key, sha, func() (io.ReadCloser, error) { return rewind(file) },
		func(tx *sql.Tx) error {
			if c.NewPackage {
				return h.DB.CreatePackageAndVersionWithinQuotaTx(tx, pkg, pv, org.ID, h.OrgQuotaBytes, audit)
			}
			return h.DB.CreatePackageVersionWithinQuotaTx(tx, pv, org.ID, h.OrgQuotaBytes, audit)
		})
	if db.IsUniqueViolation(err) {
		return nil, errVersionExists
	}
	if err != nil {
		return nil, err
	}
	return pv, nil
}

// writePublishError answers a failed commitVersion: 409 for a version that
// appeared meanwhile, 403 for a quota refusal, 500 for anything else.
func (h *PackageHandler) writePublishError(w http.ResponseWriter, org *models.Org, pkg *models.Package, version string, err error) {
	var quota *db.QuotaError
	switch {
	case errors.Is(err, errVersionExists):
		jsonError(w, fmt.Sprintf("version %s already published", version), http.StatusConflict)
	case errors.As(err, &quota):
		writeQuotaError(w, err)
	default:
		log.Printf("publish %s/%s@%s: %v", org.Name, pkg.Name, version, err)
		jsonError(w, "storage error", http.StatusInternalServerError)
	}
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
	org, pkg, ok := h.visiblePackage(w, r)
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

	ver.Present(time.Now())
	if err := h.setLifecycleHeaders(w, org.Name, pkg.Name, ver); err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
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

// DeprecateVersion handles POST /api/v1/packages/{org}/{name}/{version}/deprecate.
// The message is trimmed and at most 500 characters. A message sets the
// deprecation; an empty (or blank) message clears it, together with its sunset.
// Clearing a version that is not deprecated changes and records nothing, and the
// answer says so. This is the only way to undo a deprecation: the range route
// refuses an empty message.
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
	message := strings.TrimSpace(body.Message)
	if len(message) > maxDeprecationMessage {
		jsonError(w, "a deprecation message is at most 500 characters", http.StatusBadRequest)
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
	if message == "" && ver.Deprecated == "" {
		jsonOK(w, map[string]string{"message": "version is not deprecated; nothing to clear"})
		return
	}
	if err := h.DB.DeprecatePackageVersion(pkg.ID, ver.Version, message,
		versionAudit(r, pkg, ver.Version, map[string]any{"message": message})); err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	if message == "" {
		jsonOK(w, map[string]string{"message": "deprecation cleared"})
		return
	}
	h.notifyDeprecation(pkg, []string{ver.Version}, message, ver.SunsetAt)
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
	pkg, err := h.DB.GetPackage(org.ID, r.PathValue("name"))
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return nil, false
	}
	// A private package is invisible to someone outside its organization, so
	// it answers exactly as a package that does not exist: 404, never the 403
	// that would confirm it is there.
	if m == nil && (pkg == nil || pkg.Visibility == "private") {
		jsonError(w, "not found", http.StatusNotFound)
		return nil, false
	}
	if m == nil || !serverauth.Role(m.Role).AtLeast(minRole) {
		jsonError(w, forbidden, http.StatusForbidden)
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
	// The tombstone and its audit row commit together. The blob it retired is
	// then released under that blob's lock, which recounts live references
	// before removing the file. A publish of the same bytes takes the same
	// lock, so it cannot slip in between the count and the removal. A failed
	// removal leaves an orphan, never a broken version.
	var deleted bool
	audit := versionAudit(r, pkg, ver.Version, nil)
	err = h.Blobs.Retire(ver.TarballKey, func(tx *sql.Tx) (string, error) {
		key, ok, merr := h.DB.TombstonePackageVersionTx(tx, pkg.ID, ver.Version, audit)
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

func presentVersions(versions []*models.PackageVersion) {
	for _, v := range versions {
		v.Present(time.Now())
	}
}

package handlers

import (
	"encoding/json"
	"io"
	"mime/multipart"
	"net/http"
	"os"

	serverauth "github.com/Adhamzineldin/Veld/registry/internal/server/auth"
	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

// uploadFile is the tarball of a publish, kept in a temporary file.
type uploadFile interface {
	io.Reader
	io.Seeker
	io.Closer
}

// spooledFile is a temporary file that removes itself when closed.
type spooledFile struct{ *os.File }

func (f spooledFile) Close() error {
	err := f.File.Close()
	_ = os.Remove(f.Name())
	return err
}

// publishForm is what readPublishForm collected from the multipart body.
type publishForm struct {
	manifest *models.PublishRequest
	org      *models.Org
	file     uploadFile
}

func (f *publishForm) discard() {
	if f.file != nil {
		f.file.Close()
		f.file = nil
	}
}

// parsePublish checks the caller, then reads the multipart body part by part.
// The caller's right to publish into the target organization is checked as soon
// as the manifest is known: before the tarball is read when the manifest comes
// first (as every Veld client sends it), and in every case before anything is
// unpacked. On refusal it has written the response. The caller closes the
// returned file.
func (h *PackageHandler) parsePublish(w http.ResponseWriter, r *http.Request) (*models.User, *models.PublishRequest, *models.Org, uploadFile, bool) {
	u := serverauth.GetUser(r)
	if u == nil {
		jsonError(w, "unauthorized", http.StatusUnauthorized)
		return nil, nil, nil, nil, false
	}
	if !serverauth.TokenHasScope(r, serverauth.ScopeWrite) {
		jsonError(w, "token missing 'write' scope", http.StatusForbidden)
		return nil, nil, nil, nil, false
	}
	if tok := serverauth.GetToken(r); tok != nil && !h.Throttle.take(w, "publish|"+tok.ID, h.Throttle.Limits.PublishRule()) {
		return nil, nil, nil, nil, false
	}
	if h.RequireVerifiedEmail && !u.EmailVerified {
		jsonError(w, "verify your email before publishing", http.StatusForbidden)
		return nil, nil, nil, nil, false
	}

	// The form may carry 1 MB of field overhead on top of the tarball.
	r.Body = http.MaxBytesReader(w, r.Body, h.Limits.UploadBytes+(1<<20))
	form, ok := h.readPublishForm(w, r, u)
	if !ok {
		return nil, nil, nil, nil, false
	}
	return u, form.manifest, form.org, form.file, true
}

// readPublishForm walks the multipart parts. The manifest is parsed and its
// organization checked the moment it is seen; the tarball is spooled to a
// temporary file and never opened as an archive here.
func (h *PackageHandler) readPublishForm(w http.ResponseWriter, r *http.Request, u *models.User) (*publishForm, bool) {
	mr, err := r.MultipartReader()
	if err != nil {
		jsonError(w, "invalid multipart form", http.StatusBadRequest)
		return nil, false
	}
	form := &publishForm{}
	for {
		part, err := mr.NextPart()
		if err == io.EOF {
			break
		}
		if err != nil {
			form.discard()
			jsonError(w, "invalid multipart form", http.StatusBadRequest)
			return nil, false
		}
		ok := true
		switch part.FormName() {
		case "manifest":
			ok = h.readManifestPart(w, r, u, part, form)
		case "tarball":
			if form.file == nil {
				ok = spoolTarball(w, part, form)
			}
		}
		_ = part.Close()
		if !ok {
			form.discard()
			return nil, false
		}
	}
	if form.manifest == nil {
		form.discard()
		jsonError(w, "invalid manifest JSON", http.StatusBadRequest)
		return nil, false
	}
	if form.file == nil {
		jsonError(w, "tarball file is required", http.StatusBadRequest)
		return nil, false
	}
	return form, true
}

// readManifestPart parses the manifest and checks the caller against its org.
func (h *PackageHandler) readManifestPart(w http.ResponseWriter, r *http.Request, u *models.User, part *multipart.Part, form *publishForm) bool {
	if form.manifest != nil {
		return true // the first manifest wins, as r.FormValue did
	}
	raw, err := io.ReadAll(io.LimitReader(part, 1<<20))
	if err != nil {
		jsonError(w, "invalid multipart form", http.StatusBadRequest)
		return false
	}
	var manifest models.PublishRequest
	if err := json.Unmarshal(raw, &manifest); err != nil {
		jsonError(w, "invalid manifest JSON", http.StatusBadRequest)
		return false
	}
	if manifest.OrgName == "" || manifest.PkgName == "" || manifest.Version == "" {
		jsonError(w, "manifest must include org, name, version", http.StatusBadRequest)
		return false
	}
	if err := ValidateNames(manifest.OrgName, manifest.PkgName, manifest.Version); err != nil {
		jsonError(w, err.Error(), http.StatusBadRequest)
		return false
	}
	org, ok := publishOrg(w, r, h.DB, u, manifest.OrgName)
	if !ok {
		return false
	}
	form.manifest, form.org = &manifest, org
	return true
}

// spoolTarball copies the tarball part into a temporary file.
func spoolTarball(w http.ResponseWriter, part *multipart.Part, form *publishForm) bool {
	tmp, err := os.CreateTemp("", "veld-upload-*")
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return false
	}
	f := spooledFile{tmp}
	if _, err := io.Copy(f, part); err != nil {
		f.Close()
		jsonError(w, "invalid multipart form", http.StatusBadRequest)
		return false
	}
	form.file = f
	return true
}

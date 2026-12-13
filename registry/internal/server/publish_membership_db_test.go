package server_test

import (
	"archive/tar"
	"bytes"
	"compress/gzip"
	"mime/multipart"
	"net/http"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// A caller who is not a member of the target org gets 403 even when the upload
// is not a valid package: the membership check runs before the upload is
// unpacked and validated (it would be 422 otherwise).
func TestPublishNonMemberIsRefusedBeforeTheUploadIsValidated(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	outsider := e.Register("out@example.com", "outsider", "correct horse battery")

	r, err := e.PostPackage(outsider.Token, "acme", "lib", "1.0.0", []byte("this is not a tarball"))
	if err != nil {
		t.Fatal(err)
	}
	if r.Status != http.StatusForbidden {
		t.Fatalf("non-member with an invalid package: status %d body %s, want 403", r.Status, r.Body)
	}

	// A member with the same invalid upload still gets 422: members see no change.
	r, err = e.PostPackage(owner.Token, "acme", "lib", "1.0.0", []byte("this is not a tarball"))
	if err != nil {
		t.Fatal(err)
	}
	if r.Status != http.StatusUnprocessableEntity {
		t.Fatalf("member with an invalid package: status %d body %s, want 422", r.Status, r.Body)
	}
}

// The order of the form parts does not matter: a tarball sent before the
// manifest is still refused with 403, not unpacked.
func TestPublishNonMemberTarballFirstIsRefused(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	outsider := e.Register("out@example.com", "outsider", "correct horse battery")

	var buf bytes.Buffer
	mw := multipart.NewWriter(&buf)
	fw, _ := mw.CreateFormFile("tarball", "package.tar.gz")
	_, _ = fw.Write([]byte("not a tarball"))
	_ = mw.WriteField("manifest", `{"org":"acme","name":"lib","version":"1.0.0"}`)
	_ = mw.Close()
	req, err := http.NewRequest(http.MethodPost, e.URL+"/api/v1/packages", &buf)
	if err != nil {
		t.Fatal(err)
	}
	req.Header.Set("Content-Type", mw.FormDataContentType())
	req.Header.Set("Authorization", "Bearer "+outsider.Token)
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	if resp.StatusCode != http.StatusForbidden {
		t.Fatalf("status %d, want 403", resp.StatusCode)
	}
}

// For a member the upload is still validated as before: the cases that used to
// be checked with no database (before the membership check existed) answer the
// same statuses.
func TestPublishMemberInvalidUploads(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	good := servertest.Tarball(t, "acme", "lib", "1.0.0", "model A { id: string }\n")
	cases := []struct {
		name          string
		org, pkg, ver string
		tarball       []byte
		want          int
	}{
		{"not gzip", "acme", "lib", "1.0.0", []byte("junk"), http.StatusUnprocessableEntity},
		{"name mismatch", "acme", "other", "1.0.0", good, http.StatusUnprocessableEntity},
		{"v1 package", "acme", "lib", "1.0.0", v1Tarball(t), http.StatusUnprocessableEntity},
	}
	for _, c := range cases {
		r, err := e.PostPackage(owner.Token, c.org, c.pkg, c.ver, c.tarball)
		if err != nil {
			t.Fatal(err)
		}
		if r.Status != c.want {
			t.Errorf("%s: status %d, want %d: %s", c.name, r.Status, c.want, r.Body)
		}
	}
	// No tarball part at all.
	var buf bytes.Buffer
	mw := multipart.NewWriter(&buf)
	_ = mw.WriteField("manifest", `{"org":"acme","name":"lib","version":"1.0.0"}`)
	_ = mw.Close()
	req, _ := http.NewRequest(http.MethodPost, e.URL+"/api/v1/packages", &buf)
	req.Header.Set("Content-Type", mw.FormDataContentType())
	req.Header.Set("Authorization", "Bearer "+owner.Token)
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	if resp.StatusCode != http.StatusBadRequest {
		t.Errorf("no tarball: status %d, want 400", resp.StatusCode)
	}
}

// v1Tarball is an archive of the old format (veld.config.json, no manifest).
func v1Tarball(t *testing.T) []byte {
	t.Helper()
	var buf bytes.Buffer
	gz := gzip.NewWriter(&buf)
	tw := tar.NewWriter(gz)
	body := "{}"
	if err := tw.WriteHeader(&tar.Header{Name: "veld.config.json", Typeflag: tar.TypeReg, Mode: 0o644, Size: int64(len(body))}); err != nil {
		t.Fatal(err)
	}
	_, _ = tw.Write([]byte(body))
	_ = tw.Close()
	_ = gz.Close()
	return buf.Bytes()
}

package server_test

import (
	"bytes"
	"fmt"
	"mime/multipart"
	"net/http"
	"strings"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// The free-form "manifest" text a client puts in the publish request is not
// stored: versions are served to everyone, so the registry keeps only what it
// has validated.
func TestPublishDoesNotStoreClientManifestText(t *testing.T) {
	e := servertest.New(t)
	owner := e.Register("owner@example.com", "owner", "correct horse battery")
	e.CreateOrg(owner, "acme")
	data := servertest.Tarball(t, "acme", "lib", "1.0.0", "model A { id: string }\n")

	var buf bytes.Buffer
	mw := multipart.NewWriter(&buf)
	junk := strings.Repeat("SPOOFED-MANIFEST-TEXT ", 200)
	if err := mw.WriteField("manifest", fmt.Sprintf(`{"org":"acme","name":"lib","version":"1.0.0","manifest":%q}`, junk)); err != nil {
		t.Fatal(err)
	}
	fw, err := mw.CreateFormFile("tarball", "package.tar.gz")
	if err != nil {
		t.Fatal(err)
	}
	if _, err := fw.Write(data); err != nil {
		t.Fatal(err)
	}
	if err := mw.Close(); err != nil {
		t.Fatal(err)
	}
	req, err := http.NewRequest(http.MethodPost, e.URL+"/api/v1/packages", &buf)
	if err != nil {
		t.Fatal(err)
	}
	req.Header.Set("Content-Type", mw.FormDataContentType())
	req.Header.Set("Authorization", "Bearer "+owner.Token)
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	if resp.StatusCode != http.StatusCreated {
		t.Fatalf("publish: status %d", resp.StatusCode)
	}
	var stored string
	if err := e.DB().QueryRow(`SELECT manifest FROM package_versions`).Scan(&stored); err != nil {
		t.Fatal(err)
	}
	if strings.Contains(stored, "SPOOFED") {
		t.Fatalf("the client's manifest text was stored: %.120s", stored)
	}
	r, err := e.Do(http.MethodGet, "/api/v1/packages/acme/lib/versions", "", nil)
	if err != nil || strings.Contains(string(r.Body), "SPOOFED") {
		t.Fatalf("the client's manifest text is served: err %v body %.120s", err, r.Body)
	}
}

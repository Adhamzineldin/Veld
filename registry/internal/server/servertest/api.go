package servertest

import (
	"archive/tar"
	"bytes"
	"compress/gzip"
	"crypto/sha256"
	"encoding/hex"
	"fmt"
	"net/http"
	"testing"
)

// CreateOrg creates an organization owned by the session's user and returns its id.
func (e *Env) CreateOrg(s Session, name string) string {
	e.t.Helper()
	r, err := e.Do(http.MethodPost, "/api/v1/orgs", s.Token, map[string]string{"name": name})
	var org struct {
		ID string `json:"id"`
	}
	e.must(r, err, http.StatusCreated, "create org "+name).JSON(e.t, &org)
	return org.ID
}

// AddMember makes username a member of org with role (owner, admin or member).
// A new member is invited and accepts with the session Register or Login
// returned for that user; an existing member just gets the new role.
func (e *Env) AddMember(s Session, org, username, role string) {
	e.t.Helper()
	r, err := e.Do(http.MethodPost, "/api/v1/orgs/"+org+"/members", s.Token,
		map[string]string{"username": username, "role": role})
	if err == nil && r.Status == http.StatusOK {
		return
	}
	r = e.must(r, err, http.StatusAccepted, "invite "+username+" to "+org)
	var inv struct {
		ID string `json:"id"`
	}
	r.JSON(e.t, &inv)
	invitee, ok := e.sessionOf(username)
	if !ok {
		e.t.Fatalf("add %s to %s: no session for the invitee: Register or Login the user first", username, org)
	}
	r, err = e.Do(http.MethodPost, "/api/v1/invitations/"+inv.ID+"/accept", invitee.Token, nil)
	e.must(r, err, http.StatusOK, "accept the invitation of "+username+" to "+org)
}

// CreateAPIToken makes an API token with the given body (name, scopes,
// org_id, expires_days) and returns its plain value and id. It fails the
// test unless the server creates it.
func (e *Env) CreateAPIToken(caller string, body map[string]any) (plain, id string) {
	e.t.Helper()
	r, err := e.Do(http.MethodPost, "/api/v1/tokens", caller, body)
	r = e.must(r, err, http.StatusCreated, "create token")
	var tok struct {
		ID    string `json:"id"`
		Token string `json:"token"`
	}
	r.JSON(e.t, &tok)
	return tok.Token, tok.ID
}

// SetVisibility changes a package's visibility directly in the database; the
// HTTP API has no setter yet.
func (e *Env) SetVisibility(org, name, visibility string) {
	e.t.Helper()
	_, err := e.admin.Exec(`UPDATE packages SET visibility=$1
		WHERE name=$2 AND org_id=(SELECT id FROM orgs WHERE name=$3)`, visibility, name, org)
	if err != nil {
		e.t.Fatalf("set visibility of %s/%s: %v", org, name, err)
	}
}

// Publish uploads a package and returns the response. The caller checks the
// status, because a conflict is an answer a test may want.
func (e *Env) Publish(s Session, org, name, version string, tarball []byte) (Response, error) {
	return e.PostPackage(s.Token, org, name, version, tarball)
}

// PublishOK uploads a package and fails the test unless it is created.
func (e *Env) PublishOK(s Session, org, name, version string) []byte {
	e.t.Helper()
	data := Tarball(e.t, org, name, version, "model A { id: string }\n"+version+"\n")
	r, err := e.Publish(s, org, name, version, data)
	e.must(r, err, http.StatusCreated, "publish "+org+"/"+name+"@"+version)
	return data
}

// Tarball builds a valid package for @org/name at version. The contract
// body is part of the package, and its sha256 is listed in the manifest.
func Tarball(t testing.TB, org, name, version, contract string) []byte {
	t.Helper()
	return TarballWithManifest(t, org, name, version, contract, "")
}

// TarballWithManifest is Tarball with extra text appended to veld-package.toml,
// for example a [service] or [dependencies] table. The extra text must be
// tables only, since it follows the [files] table.
func TarballWithManifest(t testing.TB, org, name, version, contract, extra string) []byte {
	t.Helper()
	sum := sha256.Sum256([]byte(contract))
	fileSum := hex.EncodeToString(sum[:])
	manifest := fmt.Sprintf("name = \"@%s/%s\"\nversion = %q\nlanguage = \"2\"\ndescription = \"test package\"\n\n[files]\n\"contracts/a.veld\" = \"%s\"\n",
		org, name, version, fileSum) + extra

	var buf bytes.Buffer
	gz := gzip.NewWriter(&buf)
	tw := tar.NewWriter(gz)
	for _, f := range []struct{ name, body string }{
		{"veld-package.toml", manifest},
		{"contracts/a.veld", contract},
	} {
		hdr := &tar.Header{Name: f.name, Typeflag: tar.TypeReg, Mode: 0o644, Size: int64(len(f.body))}
		if err := tw.WriteHeader(hdr); err != nil {
			t.Fatal(err)
		}
		if _, err := tw.Write([]byte(f.body)); err != nil {
			t.Fatal(err)
		}
	}
	if err := tw.Close(); err != nil {
		t.Fatal(err)
	}
	if err := gz.Close(); err != nil {
		t.Fatal(err)
	}
	return buf.Bytes()
}

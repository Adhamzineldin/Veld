package servertest

import (
	"bytes"
	"encoding/json"
	"fmt"
	"io"
	"mime/multipart"
	"net/http"
	"strings"
	"testing"
)

// Response is one answer from the server, read in full.
type Response struct {
	Status int
	Header http.Header
	Body   []byte
}

// JSON decodes the body into v and fails the test when it is not JSON.
func (r Response) JSON(t *testing.T, v any) {
	t.Helper()
	if err := json.Unmarshal(r.Body, v); err != nil {
		t.Fatalf("status %d: body is not the expected JSON: %v\n%s", r.Status, err, r.Body)
	}
}

// Do sends one request. body is nil (no body), []byte (sent as is) or any
// other value (encoded as JSON). token, when set, is sent as a Bearer
// credential. It never fails the test itself, so it is safe to call from
// goroutines.
func (e *Env) Do(method, path, token string, body any) (Response, error) {
	var reader io.Reader
	switch b := body.(type) {
	case nil:
	case []byte:
		reader = bytes.NewReader(b)
	default:
		raw, err := json.Marshal(b)
		if err != nil {
			return Response{}, err
		}
		reader = bytes.NewReader(raw)
	}
	req, err := http.NewRequest(method, e.URL+path, reader)
	if err != nil {
		return Response{}, err
	}
	if body != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	if token != "" {
		req.Header.Set("Authorization", "Bearer "+token)
	}
	return send(req)
}

// PostPackage uploads a publish request: the manifest JSON and the tarball.
func (e *Env) PostPackage(token, org, name, version string, tarball []byte) (Response, error) {
	var buf bytes.Buffer
	mw := multipart.NewWriter(&buf)
	manifest := fmt.Sprintf(`{"org":%q,"name":%q,"version":%q}`, org, name, version)
	if err := mw.WriteField("manifest", manifest); err != nil {
		return Response{}, err
	}
	fw, err := mw.CreateFormFile("tarball", "package.tar.gz")
	if err != nil {
		return Response{}, err
	}
	if _, err := fw.Write(tarball); err != nil {
		return Response{}, err
	}
	if err := mw.Close(); err != nil {
		return Response{}, err
	}
	req, err := http.NewRequest(http.MethodPost, e.URL+"/api/v1/packages", &buf)
	if err != nil {
		return Response{}, err
	}
	req.Header.Set("Content-Type", mw.FormDataContentType())
	req.Header.Set("Authorization", "Bearer "+token)
	return send(req)
}

func send(req *http.Request) (Response, error) {
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		return Response{}, err
	}
	defer resp.Body.Close()
	body, err := io.ReadAll(resp.Body)
	if err != nil {
		return Response{}, err
	}
	return Response{Status: resp.StatusCode, Header: resp.Header, Body: body}, nil
}

// must fails the test unless the response has the wanted status.
func (e *Env) must(r Response, err error, want int, what string) Response {
	e.t.Helper()
	if err != nil {
		e.t.Fatalf("%s: %v", what, err)
	}
	if r.Status != want {
		e.t.Fatalf("%s: status %d, want %d: %s", what, r.Status, want, r.Body)
	}
	return r
}

// Session is a logged-in user: the session token and the user id.
type Session struct {
	Token  string
	UserID string
	// Username is filled by Register and Login.
	Username string
}

// Register creates a user and returns its session. It fails the test unless
// the registration succeeds.
func (e *Env) Register(email, username, password string) Session {
	e.t.Helper()
	r, err := e.Do(http.MethodPost, "/api/v1/auth/register", "", map[string]string{
		"email": email, "username": username, "password": password,
	})
	return e.remember(e.must(r, err, http.StatusCreated, "register "+username).session(e.t))
}

// Login logs a user in and returns the session token. It fails the test
// unless the login succeeds.
func (e *Env) Login(email, password string) Session {
	e.t.Helper()
	r, err := e.Do(http.MethodPost, "/api/v1/auth/login", "", map[string]string{
		"email": email, "password": password,
	})
	return e.remember(e.must(r, err, http.StatusOK, "login "+email).session(e.t))
}

func (r Response) session(t *testing.T) Session {
	t.Helper()
	var body struct {
		User struct {
			ID       string `json:"id"`
			Username string `json:"username"`
		} `json:"user"`
		Token string `json:"token"`
	}
	r.JSON(t, &body)
	return Session{Token: body.Token, UserID: body.User.ID, Username: body.User.Username}
}

// remember keeps the session of a registered or logged-in user, so that
// AddMember can accept an invitation on the invitee's behalf.
func (e *Env) remember(s Session) Session {
	e.mu.Lock()
	defer e.mu.Unlock()
	if e.sessions == nil {
		e.sessions = map[string]Session{}
	}
	e.sessions[strings.ToLower(s.Username)] = s
	return s
}

func (e *Env) sessionOf(username string) (Session, bool) {
	e.mu.Lock()
	defer e.mu.Unlock()
	s, ok := e.sessions[strings.ToLower(username)]
	return s, ok
}

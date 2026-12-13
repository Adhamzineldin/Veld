package server

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"mime/multipart"
	"net"
	"net/http"
	"time"

	serverauth "github.com/Adhamzineldin/Veld/registry/internal/server/auth"
)

// DemoPassword is the password of every account SeedDemo creates. The accounts
// exist only for demos: load them into a throw-away registry, never a real one.
const DemoPassword = "demo-password-2024"

// demoUsers are the accounts of the demo, in the order they are created.
var demoUsers = []struct{ Email, Username string }{
	{"owner@demo.invalid", "demo-owner"},
	{"dev@demo.invalid", "demo-dev"},
	{"partner@demo.invalid", "demo-partner"},
}

// seedClient talks to the registry's own HTTP API in this process, so the demo
// data goes through the same checks as real data.
type seedClient struct {
	base string
	out  io.Writer
}

// SeedDemo loads demo data into the registry that cfg names: a platform
// organization with a library (three versions) and two services, a partner
// organization with a service that depends on them, a deprecation, a yank and
// deployment records. It runs the registry's HTTP API on a loopback port for
// the duration of the call and calls it, so every rule applies. It is safe to
// run again: what exists is kept, and each step reports "ok" or "already
// there". It does not start the server and nothing calls it at start-up.
func SeedDemo(cfg Config, out io.Writer) error {
	for _, u := range demoUsers {
		if _, err := CreateAccount(cfg.DSN, u.Email, u.Username, DemoPassword); err != nil && !errors.Is(err, errNameTaken) {
			return fmt.Errorf("create %s: %w", u.Username, err)
		}
	}
	if cfg.JWTSecret == "" {
		cfg.JWTSecret = serverauth.GenerateID() + serverauth.GenerateID()
	}
	cfg.Email.Host = "" // a demo never sends mail
	srv, err := New(cfg)
	if err != nil {
		return err
	}
	defer srv.Close()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		return err
	}
	hs := &http.Server{Handler: srv.Handler(), ReadHeaderTimeout: 10 * time.Second}
	go func() { _ = hs.Serve(ln) }()
	defer func() {
		ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		_ = hs.Shutdown(ctx)
	}()
	c := &seedClient{base: "http://" + ln.Addr().String(), out: out}
	return c.loadDemo()
}

// call sends one request. A body is JSON-encoded. It returns the status and the
// response body.
func (c *seedClient) call(method, path, token string, body any) (int, []byte, error) {
	var rd io.Reader
	if body != nil {
		raw, err := json.Marshal(body)
		if err != nil {
			return 0, nil, err
		}
		rd = bytes.NewReader(raw)
	}
	req, err := http.NewRequest(method, c.base+path, rd)
	if err != nil {
		return 0, nil, err
	}
	return c.send(req, token, "application/json")
}

func (c *seedClient) send(req *http.Request, token, contentType string) (int, []byte, error) {
	req.Header.Set("Content-Type", contentType)
	if token != "" {
		req.Header.Set("Authorization", "Bearer "+token)
	}
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		return 0, nil, err
	}
	defer resp.Body.Close()
	data, err := io.ReadAll(resp.Body)
	return resp.StatusCode, data, err
}

// step runs a call that succeeds with ok (any 2xx) or is already done
// (409), and says which. Anything else stops the seed.
func (c *seedClient) step(what, method, path, token string, body any) error {
	status, data, err := c.call(method, path, token, body)
	return c.report(what, status, data, err)
}

func (c *seedClient) report(what string, status int, data []byte, err error) error {
	switch {
	case err != nil:
		return fmt.Errorf("%s: %w", what, err)
	case status >= 200 && status < 300:
		fmt.Fprintf(c.out, "ok            %s\n", what)
	case status == http.StatusConflict:
		fmt.Fprintf(c.out, "already there %s\n", what)
	default:
		return fmt.Errorf("%s: status %d: %s", what, status, bytes.TrimSpace(data))
	}
	return nil
}

// login returns the session token of a demo user.
func (c *seedClient) login(email string) (string, error) {
	status, data, err := c.call(http.MethodPost, "/api/v1/auth/login", "",
		map[string]string{"email": email, "password": DemoPassword})
	if err != nil {
		return "", err
	}
	var body struct {
		Token string `json:"token"`
	}
	if status != http.StatusOK || json.Unmarshal(data, &body) != nil || body.Token == "" {
		return "", fmt.Errorf("log in %s: status %d: %s", email, status, bytes.TrimSpace(data))
	}
	return body.Token, nil
}

// publish uploads one package version built by demoTarball.
func (c *seedClient) publish(token, org, name, version, extra string) error {
	var buf bytes.Buffer
	mw := multipart.NewWriter(&buf)
	manifest := fmt.Sprintf(`{"org":%q,"name":%q,"version":%q}`, org, name, version)
	if err := mw.WriteField("manifest", manifest); err != nil {
		return err
	}
	fw, err := mw.CreateFormFile("tarball", "package.tar.gz")
	if err != nil {
		return err
	}
	data, err := demoTarball(org, name, version, extra)
	if err != nil {
		return err
	}
	if _, err := fw.Write(data); err != nil {
		return err
	}
	if err := mw.Close(); err != nil {
		return err
	}
	req, err := http.NewRequest(http.MethodPost, c.base+"/api/v1/packages", &buf)
	if err != nil {
		return err
	}
	status, body, err := c.send(req, token, mw.FormDataContentType())
	return c.report(fmt.Sprintf("publish @%s/%s@%s", org, name, version), status, body, err)
}

package server_test

import (
	"bufio"
	"bytes"
	"encoding/json"
	"io"
	"log"
	"net"
	"net/http"
	"net/http/cookiejar"
	"net/http/httptest"
	"regexp"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/Adhamzineldin/Veld/registry/internal/server"
	"github.com/Adhamzineldin/Veld/registry/internal/server/email"
	"github.com/Adhamzineldin/Veld/registry/internal/server/handlers"
	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// syncBuffer collects the standard log output; the email goroutines write to
// it while the test reads it.
type syncBuffer struct {
	mu  sync.Mutex
	buf bytes.Buffer
}

func (b *syncBuffer) Write(p []byte) (int, error) {
	b.mu.Lock()
	defer b.mu.Unlock()
	return b.buf.Write(p)
}

func (b *syncBuffer) String() string {
	b.mu.Lock()
	defer b.mu.Unlock()
	return b.buf.String()
}

// startRejectingSMTP runs a fake SMTP server that refuses every recipient with
// a reply that echoes the address, the way real servers do.
func startRejectingSMTP(t *testing.T) (host string, port int) {
	t.Helper()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { ln.Close() })
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			go rejectRecipients(c)
		}
	}()
	addr := ln.Addr().(*net.TCPAddr)
	return addr.IP.String(), addr.Port
}

func rejectRecipients(c net.Conn) {
	defer c.Close()
	r := bufio.NewReader(c)
	reply := func(line string) { _, _ = io.WriteString(c, line+"\r\n") }
	reply("220 fake.test ESMTP")
	for {
		line, err := r.ReadString('\n')
		if err != nil {
			return
		}
		cmd := strings.ToUpper(strings.TrimSpace(line))
		switch {
		case strings.HasPrefix(cmd, "EHLO"), strings.HasPrefix(cmd, "HELO"):
			reply("250 fake.test")
		case strings.HasPrefix(cmd, "MAIL FROM"):
			reply("250 ok")
		case strings.HasPrefix(cmd, "RCPT TO"):
			addr := strings.Trim(line[strings.Index(line, "<"):], "<>\r\n ")
			reply("550 5.1.1 <" + addr + ">: recipient rejected")
		case strings.HasPrefix(cmd, "QUIT"):
			reply("221 bye")
			return
		default:
			reply("503 bad sequence")
		}
	}
}

// Logs must never carry an email address, a password, or a verification token,
// even when the SMTP server's refusal echoes the address.
func TestEmailLogsNeverCarryAddressPasswordOrToken(t *testing.T) {
	e := servertest.Database(t)
	smtpHost, smtpPort := startRejectingSMTP(t)
	srv, err := server.New(server.Config{
		DSN:          e.DSN(),
		StoragePath:  t.TempDir(),
		JWTSecret:    servertest.JWTSecret,
		BaseURL:      "http://registry.test",
		Email:        email.Config{Host: smtpHost, Port: smtpPort, From: "noreply@veld.test"},
		Registration: handlers.Registration{Mode: handlers.RegistrationOpen},
	})
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	ts := httptest.NewServer(srv.Handler())
	t.Cleanup(func() { ts.Close(); srv.Close() })

	var logs syncBuffer
	oldOut := log.Writer()
	log.SetOutput(&logs)
	t.Cleanup(func() { log.SetOutput(oldOut) })

	jar, _ := cookiejar.New(nil)
	client := &http.Client{Jar: jar}
	const address, password = "redact.me@example.com", "correct-horse-battery-staple"
	post := func(path string, body any) {
		t.Helper()
		raw, _ := json.Marshal(body)
		resp, err := client.Post(ts.URL+path, "application/json", bytes.NewReader(raw))
		if err != nil {
			t.Fatal(err)
		}
		resp.Body.Close()
		if resp.StatusCode >= 500 {
			t.Fatalf("%s: status %d", path, resp.StatusCode)
		}
	}
	post("/api/v1/auth/register", map[string]string{"email": address, "username": "redactor", "password": password})
	waitForSMTPErrors(t, &logs, 1)
	post("/api/v1/auth/resend-verification", nil)
	waitForSMTPErrors(t, &logs, 2)

	out := logs.String()
	if !strings.Contains(out, "[smtp] ERROR RCPT TO") {
		t.Fatalf("the refusal was not logged, so the test proves nothing:\n%s", out)
	}
	if !strings.Contains(out, "<recipient>") {
		t.Errorf("the refusal echoed the address and it was not replaced:\n%s", out)
	}
	for _, secret := range []string{address, "redact.me", password} {
		if strings.Contains(out, secret) {
			t.Errorf("log contains %q:\n%s", secret, out)
		}
	}
	// The table holds hashes, so also refuse any 64-digit hex value: that is the
	// shape of the emailed token and of its stored hash.
	if m := regexp.MustCompile(`[0-9a-f]{64}`).FindString(out); m != "" {
		t.Errorf("log contains a token-shaped value %q:\n%s", m, out)
	}
	for _, token := range verificationTokens(t, e) {
		if strings.Contains(out, token) {
			t.Errorf("log contains a verification token")
		}
	}
}

// waitForSMTPErrors waits until at least n SMTP failures have been logged.
func waitForSMTPErrors(t *testing.T, logs *syncBuffer, n int) {
	t.Helper()
	deadline := time.Now().Add(10 * time.Second)
	for time.Now().Before(deadline) {
		if strings.Count(logs.String(), "[smtp] ERROR") >= n {
			return
		}
		time.Sleep(20 * time.Millisecond)
	}
	t.Fatalf("only %d SMTP failures logged, want %d:\n%s", strings.Count(logs.String(), "[smtp] ERROR"), n, logs.String())
}

func verificationTokens(t *testing.T, e *servertest.Env) []string {
	t.Helper()
	rows, err := e.DB().Query(`SELECT token FROM email_verification_tokens`)
	if err != nil {
		t.Fatal(err)
	}
	defer rows.Close()
	var out []string
	for rows.Next() {
		var tok string
		if err := rows.Scan(&tok); err != nil {
			t.Fatal(err)
		}
		out = append(out, tok)
	}
	if len(out) == 0 {
		t.Fatal("no verification token was created")
	}
	return out
}

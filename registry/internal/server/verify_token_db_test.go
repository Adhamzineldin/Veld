package server_test

import (
	"bufio"
	"crypto/sha256"
	"encoding/hex"
	"io"
	"net"
	"net/http"
	"regexp"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/Adhamzineldin/Veld/registry/internal/server"
	"github.com/Adhamzineldin/Veld/registry/internal/server/email"
	"github.com/Adhamzineldin/Veld/registry/internal/server/ratelimit"
	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// tokenMailbox is a fake SMTP server that accepts every message and keeps its text.
type tokenMailbox struct {
	mu   sync.Mutex
	mail []string
}

func (m *tokenMailbox) messages() []string {
	m.mu.Lock()
	defer m.mu.Unlock()
	return append([]string(nil), m.mail...)
}

func startMailbox(t *testing.T) (*tokenMailbox, email.Config) {
	t.Helper()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { ln.Close() })
	box := &tokenMailbox{}
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			go box.serve(c)
		}
	}()
	addr := ln.Addr().(*net.TCPAddr)
	return box, email.Config{Host: addr.IP.String(), Port: addr.Port, From: "noreply@veld.test"}
}

func (m *tokenMailbox) serve(c net.Conn) {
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
		case strings.HasPrefix(cmd, "MAIL FROM"), strings.HasPrefix(cmd, "RCPT TO"):
			reply("250 ok")
		case cmd == "DATA":
			reply("354 go ahead")
			m.readData(r)
			reply("250 queued")
		case strings.HasPrefix(cmd, "QUIT"):
			reply("221 bye")
			return
		default:
			reply("503 bad sequence")
		}
	}
}

func (m *tokenMailbox) readData(r *bufio.Reader) {
	var sb strings.Builder
	for {
		line, err := r.ReadString('\n')
		if err != nil || line == ".\r\n" {
			break
		}
		sb.WriteString(line)
	}
	m.mu.Lock()
	m.mail = append(m.mail, sb.String())
	m.mu.Unlock()
}

var verifyLink = regexp.MustCompile(`token=([0-9a-f]{64})`)

// lastToken waits for the n-th mail and returns the verification token in its link.
func (m *tokenMailbox) lastToken(t *testing.T, n int) string {
	t.Helper()
	deadline := time.Now().Add(10 * time.Second)
	for time.Now().Before(deadline) {
		if msgs := m.messages(); len(msgs) >= n {
			found := verifyLink.FindStringSubmatch(msgs[n-1])
			if found == nil {
				t.Fatalf("no verification link in the mail:\n%s", msgs[n-1])
			}
			return found[1]
		}
		time.Sleep(20 * time.Millisecond)
	}
	t.Fatalf("mail %d never arrived", n)
	return ""
}

func mailEnv(t *testing.T) (*servertest.Env, *tokenMailbox) {
	t.Helper()
	box, cfg := startMailbox(t)
	e := servertest.Database(t)
	e.StartWith(func(c *server.Config) { c.Email = cfg })
	return e, box
}

// The emailed token is the only copy of its secret: the database keeps a
// hash, so a copy of the table cannot verify an address.
func TestVerificationTokenIsStoredHashed(t *testing.T) {
	e, box := mailEnv(t)
	s := e.Register("hash@example.com", "hasher", "correct horse battery")
	plain := box.lastToken(t, 1)

	var stored string
	if err := e.DB().QueryRow(`SELECT token FROM email_verification_tokens`).Scan(&stored); err != nil {
		t.Fatal(err)
	}
	sum := sha256.Sum256([]byte(plain))
	if stored == plain || stored != hex.EncodeToString(sum[:]) {
		t.Fatalf("stored value %q is not the SHA-256 of the emailed token", stored)
	}
	expectStatus(t, e, http.MethodPost, "/api/v1/auth/verify-email", "", map[string]string{"token": stored}, http.StatusBadRequest)
	expectStatus(t, e, http.MethodPost, "/api/v1/auth/verify-email", "", map[string]string{"token": plain}, http.StatusOK)
	expectStatus(t, e, http.MethodPost, "/api/v1/auth/verify-email", "", map[string]string{"token": plain}, http.StatusBadRequest)

	var verified bool
	if err := e.DB().QueryRow(`SELECT email_verified FROM users WHERE id=$1`, s.UserID).Scan(&verified); err != nil || !verified {
		t.Fatalf("email_verified = %v, err %v; want true", verified, err)
	}
}

// Resend-verification is limited per account (default 5 an hour, here 2), with
// 429 and Retry-After; another account is not affected.
func TestResendVerificationIsLimitedPerAccount(t *testing.T) {
	box, cfg := startMailbox(t)
	e := servertest.Database(t)
	e.StartWith(func(c *server.Config) {
		c.Email = cfg
		c.RateLimits = ratelimit.Limits{ResendVerification: 2}
	})
	a := e.Register("resend-a@example.com", "resenda", "correct horse battery")
	b := e.Register("resend-b@example.com", "resendb", "correct horse battery")
	const path = "/api/v1/auth/resend-verification"
	for i := 0; i < 2; i++ {
		expectStatus(t, e, http.MethodPost, path, a.Token, nil, http.StatusOK)
	}
	r, err := e.Do(http.MethodPost, path, a.Token, nil)
	wantLimited(t, r, err, "third resend in an hour")
	expectStatus(t, e, http.MethodPost, path, b.Token, nil, http.StatusOK)
	if box.lastToken(t, 1) == "" {
		t.Fatal("no mail")
	}
}

func TestResendVerificationDefaultsToFiveAnHour(t *testing.T) {
	if got := (ratelimit.Limits{}).WithDefaults().ResendVerificationRule(); got.Limit != 5 || got.Window != time.Hour {
		t.Fatalf("default resend rule = %+v, want 5 per hour", got)
	}
	if err := (ratelimit.Limits{ResendVerification: -1}).Validate(); err == nil {
		t.Fatal("a negative resend limit was accepted")
	}
}

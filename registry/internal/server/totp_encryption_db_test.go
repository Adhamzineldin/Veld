package server_test

import (
	"bytes"
	"encoding/base64"
	"log"
	"net/http"
	"strings"
	"testing"
	"time"

	"github.com/Adhamzineldin/Veld/registry/internal/server"
	serverauth "github.com/Adhamzineldin/Veld/registry/internal/server/auth"
	"github.com/Adhamzineldin/Veld/registry/internal/server/handlers"
	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

var (
	totpKeyA = base64.StdEncoding.EncodeToString([]byte("0123456789abcdef0123456789abcdef"))
	totpKeyB = base64.StdEncoding.EncodeToString([]byte("ffffffffffffffffffffffffffffffff"))
)

// enableTwoFactor turns 2FA on through the API and returns the plain secret.
func enableTwoFactor(t *testing.T, e *servertest.Env, s servertest.Session) string {
	t.Helper()
	secret, code := startReplacement(t, e, s)
	expectStatus(t, e, http.MethodPost, "/api/v1/auth/confirm-totp", s.Token,
		map[string]string{"code": code, "password": replayPW}, http.StatusOK)
	return secret
}

func storedSecrets(t *testing.T, e *servertest.Env, userID string) (secret, pending string) {
	t.Helper()
	if err := e.DB().QueryRow(`SELECT totp_secret, pending_totp_secret FROM users WHERE id=$1`, userID).Scan(&secret, &pending); err != nil {
		t.Fatal(err)
	}
	return secret, pending
}

// openServer starts a server on the test database and reports its start-up
// error, which servertest.StartWith would turn into a test failure.
func openServer(t *testing.T, e *servertest.Env, key string) error {
	t.Helper()
	srv, err := server.New(server.Config{
		DSN: e.DSN(), StoragePath: t.TempDir(), JWTSecret: servertest.JWTSecret, TOTPKey: key,
		Registration: handlers.Registration{Mode: handlers.RegistrationOpen},
	})
	if err == nil {
		srv.Close()
	}
	return err
}

// With a key set, a new secret is stored encrypted (also the pending one),
// never in plain, and sign-in with a code still works.
func TestTOTPSecretsAreStoredEncryptedWithAKey(t *testing.T) {
	e := servertest.Database(t)
	e.StartWith(func(c *server.Config) { c.TOTPKey = totpKeyA })
	s := e.Register("enc@example.com", "encuser", replayPW)

	secret, code := startReplacement(t, e, s)
	if _, pending := storedSecrets(t, e, s.UserID); !strings.HasPrefix(pending, "enc:v1:") || strings.Contains(pending, secret) {
		t.Fatalf("pending secret stored as %q", pending)
	}
	expectStatus(t, e, http.MethodPost, "/api/v1/auth/confirm-totp", s.Token,
		map[string]string{"code": code, "password": replayPW}, http.StatusOK)
	stored, pending := storedSecrets(t, e, s.UserID)
	if !strings.HasPrefix(stored, "enc:v1:") || strings.Contains(stored, secret) || pending != "" {
		t.Fatalf("stored secret %q, pending %q", stored, pending)
	}
	next, err := serverauth.CodeAt(secret, time.Now().Add(30*time.Second))
	if err != nil {
		t.Fatal(err)
	}
	expectStatus(t, e, http.MethodPost, "/api/v1/auth/totp-login", "",
		map[string]string{"partial": partialLogin(t, e, "enc@example.com", replayPW), "code": next}, http.StatusOK)
}

// Without a key the secrets stay plain and the server warns at start.
func TestTOTPSecretsStayPlainWithoutAKeyAndTheServerWarns(t *testing.T) {
	var logs bytes.Buffer
	previous := log.Writer()
	log.SetOutput(&logs)
	t.Cleanup(func() { log.SetOutput(previous) })
	e := servertest.New(t)
	if !strings.Contains(logs.String(), "no TOTP key is set") {
		t.Fatalf("no warning at start-up; log: %s", logs.String())
	}
	s := e.Register("plain@example.com", "plainuser", replayPW)
	secret := enableTwoFactor(t, e, s)
	if stored, _ := storedSecrets(t, e, s.UserID); stored != secret {
		t.Fatalf("stored %q, want the plain secret", stored)
	}
}

// Secrets that are plain when a key is first set are encrypted at that start,
// and the account still signs in with its old authenticator.
func TestExistingPlainSecretsAreEncryptedAtTheNextStart(t *testing.T) {
	e := servertest.Database(t)
	e.Start()
	s := e.Register("up@example.com", "upuser", replayPW)
	secret := enableTwoFactor(t, e, s)
	startReplacement(t, e, s) // leaves a plain pending secret too
	if stored, _ := storedSecrets(t, e, s.UserID); stored != secret {
		t.Fatal("setup: the secret is not plain")
	}

	e.StartWith(func(c *server.Config) { c.TOTPKey = totpKeyA })
	stored, pending := storedSecrets(t, e, s.UserID)
	if !strings.HasPrefix(stored, "enc:v1:") || !strings.HasPrefix(pending, "enc:v1:") {
		t.Fatalf("after the start: secret %q pending %q", stored, pending)
	}
	code, err := serverauth.CodeAt(secret, time.Now().Add(30*time.Second))
	if err != nil {
		t.Fatal(err)
	}
	expectStatus(t, e, http.MethodPost, "/api/v1/auth/totp-login", "",
		map[string]string{"partial": partialLogin(t, e, "up@example.com", replayPW), "code": code}, http.StatusOK)

	// Starting again with the same key changes nothing.
	if err := openServer(t, e, totpKeyA); err != nil {
		t.Fatal(err)
	}
	if again, _ := storedSecrets(t, e, s.UserID); again != stored {
		t.Fatal("a restart re-encrypted a stored secret")
	}
}

// Encrypted secrets with no key, or with another key, stop the start with a
// clear message, and 2FA stays on in the database.
func TestEncryptedSecretsRefuseToStartWithoutTheirKey(t *testing.T) {
	e := servertest.Database(t)
	e.StartWith(func(c *server.Config) { c.TOTPKey = totpKeyA })
	s := e.Register("lost@example.com", "lostuser", replayPW)
	enableTwoFactor(t, e, s)

	err := openServer(t, e, "")
	if err == nil || !strings.Contains(err.Error(), "no TOTP key is set") || !strings.Contains(err.Error(), "VELD_TOTP_KEY") {
		t.Fatalf("no key: err = %v", err)
	}
	err = openServer(t, e, totpKeyB)
	if err == nil || !strings.Contains(err.Error(), "not the key") {
		t.Fatalf("wrong key: err = %v", err)
	}
	if !totpEnabled(t, e, s.UserID) {
		t.Fatal("a refused start changed the 2FA state")
	}
	if err := openServer(t, e, totpKeyA); err != nil {
		t.Fatalf("the right key: %v", err)
	}
}

// A ciphertext copied to another account does not open (the account id is
// authenticated with the value).
func TestEncryptedSecretIsBoundToItsAccount(t *testing.T) {
	e := servertest.Database(t)
	e.StartWith(func(c *server.Config) { c.TOTPKey = totpKeyA })
	a := e.Register("a@example.com", "usera", replayPW)
	b := e.Register("b@example.com", "userb", replayPW)
	enableTwoFactor(t, e, a)
	stored, _ := storedSecrets(t, e, a.UserID)
	if _, err := e.DB().Exec(`UPDATE users SET totp_enabled=true, totp_secret=$1 WHERE id=$2`, stored, b.UserID); err != nil {
		t.Fatal(err)
	}
	if err := openServer(t, e, totpKeyA); err == nil {
		t.Fatal("a secret copied between accounts was accepted at start-up")
	}
}

// A malformed key stops the start before the database is touched.
func TestMalformedTOTPKeyRefusesToStart(t *testing.T) {
	for _, key := range []string{"short", strings.Repeat("z", 64), base64.StdEncoding.EncodeToString([]byte("only 16 bytes!!!!"))} {
		_, err := server.New(server.Config{JWTSecret: servertest.JWTSecret, TOTPKey: key})
		if err == nil || !strings.Contains(err.Error(), "TOTP key") {
			t.Errorf("key %q: err = %v", key, err)
		}
	}
}

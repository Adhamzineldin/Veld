package server_test

import (
	"fmt"
	"net/http"
	"strings"
	"testing"
	"time"

	"github.com/Adhamzineldin/Veld/registry/internal/server/db"
	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
	"golang.org/x/crypto/bcrypt"
)

// Registration normalises the address and the username to lowercase, refuses
// malformed names and passwords outside 8 to 72 bytes, and answers 409 for a
// taken name in any case.
func TestRegistrationValidation(t *testing.T) {
	e := servertest.New(t)

	t.Run("mixed case is stored lowercased", func(t *testing.T) {
		e.Register("Admin@Example.COM", "ADMIN", "correct horse battery")
		var email, username string
		if err := e.DB().QueryRow(`SELECT email, username FROM users WHERE username='admin'`).Scan(&email, &username); err != nil {
			t.Fatal(err)
		}
		if email != "admin@example.com" || username != "admin" {
			t.Fatalf("stored %q / %q, want lowercase admin@example.com / admin", email, username)
		}
	})

	invalid := []struct{ name, email, username, password string }{
		{"username too short", "a@example.com", "ab", "correct horse"},
		{"username with a space", "b@example.com", "bad name", "correct horse"},
		{"username starts with a dash", "c@example.com", "-dash", "correct horse"},
		{"email without a domain", "not-an-email", "dana", "correct horse"},
		{"email with a display name", "Dana <dana@example.com>", "dana", "correct horse"},
		{"password of 7 bytes", "e@example.com", "eli", "1234567"},
		{"password of 73 bytes", "f@example.com", "fay", strings.Repeat("p", 73)},
	}
	for _, c := range invalid {
		t.Run(c.name, func(t *testing.T) {
			r, err := e.Do(http.MethodPost, "/api/v1/auth/register", "", map[string]string{
				"email": c.email, "username": c.username, "password": c.password,
			})
			if err != nil || r.Status != http.StatusBadRequest {
				t.Fatalf("status %d, err %v, want 400", r.Status, err)
			}
		})
	}

	t.Run("password of exactly 72 bytes is accepted", func(t *testing.T) {
		e.Register("long@example.com", "longpass", strings.Repeat("p", 72))
	})

	taken := []struct{ name, email, username string }{
		{"same address, other case", "ADMIN@example.com", "someone"},
		{"same name, other case", "someone@example.com", "Admin"},
		{"same address and name", "Admin@Example.com", "ADMIN"},
	}
	for _, c := range taken {
		t.Run(c.name, func(t *testing.T) {
			r, err := e.Do(http.MethodPost, "/api/v1/auth/register", "", map[string]string{
				"email": c.email, "username": c.username, "password": "correct horse battery",
			})
			if err != nil || r.Status != http.StatusConflict {
				t.Fatalf("status %d, err %v, want 409", r.Status, err)
			}
		})
	}
}

// An older database can hold accounts whose addresses or names differ only
// in case. The server must still start (the case-insensitive unique indexes
// are then skipped), and those accounts keep working.
func TestLegacyCaseDuplicateAccountsStillStart(t *testing.T) {
	e := servertest.Database(t)
	store, err := db.Open(e.DSN()) // creates the current schema
	if err != nil {
		t.Fatal(err)
	}
	store.Close()
	if _, err := e.DB().Exec(`DROP INDEX users_email_lower; DROP INDEX users_username_lower`); err != nil {
		t.Fatal(err)
	}

	hash, err := bcrypt.GenerateFromPassword([]byte("legacy password"), bcrypt.MinCost)
	if err != nil {
		t.Fatal(err)
	}
	now := time.Now().UTC()
	// The usernames collide in case too, so both case-insensitive indexes are skipped.
	accounts := []struct{ email, username string }{
		{"Dup@Example.com", "Legacy"},
		{"dup@example.com", "legacy"},
	}
	for i, a := range accounts {
		_, err := e.DB().Exec(`INSERT INTO users(id,email,username,password_hash,created_at) VALUES($1,$2,$3,$4,$5)`,
			fmt.Sprintf("legacy-%d", i), a.email, a.username, string(hash), now.Add(time.Duration(i)*time.Minute))
		if err != nil {
			t.Fatal(err)
		}
	}

	e.Start() // must not fail on the duplicates

	var indexes int
	if err := e.DB().QueryRow(`SELECT count(*) FROM pg_indexes WHERE indexname IN ('users_email_lower','users_username_lower')`).Scan(&indexes); err != nil {
		t.Fatal(err)
	}
	if indexes != 0 {
		t.Fatalf("case-insensitive indexes were created over duplicates: %d", indexes)
	}
	e.Login("DUP@example.com", "legacy password")
	e.Register("fresh@example.com", "fresh", "correct horse battery")
}

// A JSON body over 64 KB is refused before it is decoded, and nothing is
// created from it.
func TestOversizedJSONBodyIsRefused(t *testing.T) {
	e := servertest.New(t)
	e.Register("small@example.com", "small", "correct horse battery")

	big := fmt.Sprintf(`{"email":"big@example.com","username":"bigone","password":"%s"}`, strings.Repeat("p", 70<<10))
	r, err := e.Do(http.MethodPost, "/api/v1/auth/register", "", []byte(big))
	if err != nil || r.Status != http.StatusBadRequest {
		t.Fatalf("status %d, err %v, want 400 for a 70 KB body", r.Status, err)
	}
	var users int
	if err := e.DB().QueryRow(`SELECT count(*) FROM users`).Scan(&users); err != nil {
		t.Fatal(err)
	}
	if users != 1 {
		t.Fatalf("%d users, want only the small one", users)
	}
}

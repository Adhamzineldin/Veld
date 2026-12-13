package handlers

import (
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
	"golang.org/x/crypto/bcrypt"
)

func TestRequireReplaceProof(t *testing.T) {
	on := &models.User{TOTPEnabled: true}
	off := &models.User{}
	cases := []struct {
		name     string
		user     *models.User
		password string
		current  string
		ok       bool
	}{
		{"first setup needs nothing more", off, "", "", true},
		{"replace with session only (stolen cookie)", on, "", "", false},
		{"replace with password only", on, "correct horse", "", false},
		{"replace with code only", on, "", "123456", false},
		{"replace with password and current code", on, "correct horse", "123456", true},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			if err := requireReplaceProof(c.user, c.password, c.current); (err == nil) != c.ok {
				t.Fatalf("requireReplaceProof = %v, want ok=%v", err, c.ok)
			}
		})
	}
}

func TestPasswordMatches(t *testing.T) {
	hash, err := bcrypt.GenerateFromPassword([]byte("correct horse"), bcrypt.MinCost)
	if err != nil {
		t.Fatal(err)
	}
	u := &models.User{PasswordHash: string(hash)}
	if !passwordMatches(u, "correct horse") {
		t.Fatal("the right password is refused")
	}
	if passwordMatches(u, "wrong") {
		t.Fatal("a wrong password is accepted")
	}
	if passwordMatches(nil, "correct horse") {
		t.Fatal("an unknown user is accepted")
	}
	if cost, err := bcrypt.Cost(dummyHash()); err != nil || cost != bcrypt.DefaultCost {
		t.Fatalf("dummy hash cost = %d (%v), want %d like real accounts", cost, err, bcrypt.DefaultCost)
	}
}

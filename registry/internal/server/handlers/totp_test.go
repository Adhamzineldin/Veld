package handlers

import (
	"testing"

	serverauth "github.com/Adhamzineldin/Veld/registry/internal/server/auth"
	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
	"golang.org/x/crypto/bcrypt"
)

func TestCheckReplaceTOTP(t *testing.T) {
	hash, err := bcrypt.GenerateFromPassword([]byte("correct horse"), bcrypt.MinCost)
	if err != nil {
		t.Fatal(err)
	}
	secret, err := serverauth.GenerateTOTPSecret()
	if err != nil {
		t.Fatal(err)
	}
	code, err := serverauth.CurrentTOTP(secret)
	if err != nil {
		t.Fatal(err)
	}
	wrong := "000000"
	if wrong == code {
		wrong = "111111"
	}
	on := &models.User{PasswordHash: string(hash), TOTPEnabled: true, TOTPSecret: secret}
	off := &models.User{PasswordHash: string(hash)}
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
		{"replace with code only", on, "", code, false},
		{"replace with a wrong password", on, "wrong", code, false},
		{"replace with a wrong code", on, "correct horse", wrong, false},
		{"replace with password and current code", on, "correct horse", code, true},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			if err := checkReplaceTOTP(c.user, c.password, c.current); (err == nil) != c.ok {
				t.Fatalf("checkReplaceTOTP = %v, want ok=%v", err, c.ok)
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

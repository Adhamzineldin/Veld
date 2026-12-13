package handlers

import (
	"errors"
	"net/mail"
	"regexp"
	"strings"
	"time"

	"golang.org/x/crypto/bcrypt"

	serverauth "github.com/Adhamzineldin/Veld/registry/internal/server/auth"
	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

// Registration limits. bcrypt reads at most 72 bytes of a password and
// refuses longer ones, so a longer password is a 400, not a 500.
const (
	minPasswordBytes = 8
	maxPasswordBytes = 72
	maxEmailLength   = 254
)

// usernameRe: 3 to 32 characters, lowercase letters, digits, '-' and '_',
// starting with a letter or digit.
var usernameRe = regexp.MustCompile(`^[a-z0-9][a-z0-9_-]{2,31}$`)

// normalizeRegistration checks the registration fields and returns the email
// and username in the form they are stored: trimmed and lowercased, so
// "Admin" and "admin" are one name.
func normalizeRegistration(email, username, password string) (string, string, error) {
	email = strings.ToLower(strings.TrimSpace(email))
	username = strings.ToLower(strings.TrimSpace(username))
	if email == "" || username == "" || password == "" {
		return "", "", errors.New("email, username and password are required")
	}
	if len(email) > maxEmailLength {
		return "", "", errors.New("email address is too long")
	}
	if addr, err := mail.ParseAddress(email); err != nil || addr.Address != email {
		return "", "", errors.New("email address is not valid")
	}
	if !usernameRe.MatchString(username) {
		return "", "", errors.New("username must be 3 to 32 characters: letters, digits, '-' and '_', starting with a letter or digit")
	}
	if err := checkPassword(password); err != nil {
		return "", "", err
	}
	return email, username, nil
}

// checkPassword enforces the length rule every password must meet.
func checkPassword(password string) error {
	if len(password) < minPasswordBytes || len(password) > maxPasswordBytes {
		return errors.New("password must be 8 to 72 bytes long")
	}
	return nil
}

// errPasswordHash is the only failure of NewAccount that is not the caller's fault.
var errPasswordHash = errors.New("could not hash password")

// NewAccount checks the registration fields and returns the account to store,
// with its password hashed. Registration and the operator's create-user command
// both use it, so they accept and store the same names.
func NewAccount(email, username, password string) (*models.User, error) {
	emailAddr, name, err := normalizeRegistration(email, username, password)
	if err != nil {
		return nil, err
	}
	return newAccount(emailAddr, name, password)
}

// newAccount hashes the password of an already checked registration and
// returns the account to store.
func newAccount(emailAddr, name, password string) (*models.User, error) {
	hash, err := bcrypt.GenerateFromPassword([]byte(password), bcrypt.DefaultCost)
	if err != nil {
		return nil, errPasswordHash
	}
	return &models.User{
		ID:           serverauth.GenerateID(),
		Email:        emailAddr,
		Username:     name,
		PasswordHash: string(hash),
		CreatedAt:    time.Now().UTC(),
	}, nil
}

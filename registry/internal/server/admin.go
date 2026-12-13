package server

import (
	"errors"
	"fmt"

	"github.com/Adhamzineldin/Veld/registry/internal/server/db"
	"github.com/Adhamzineldin/Veld/registry/internal/server/handlers"
	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

// errNameTaken is what the operator sees for a duplicate. It does not say
// which of the two fields clashed, so it reveals nothing about other accounts.
var errNameTaken = errors.New("email or username already taken")

// CreateAccount stores a new account for an operator. It uses the same checks
// and hashing as self-service registration, but the account is verified and it does not look at the
// registration mode, so it works while registration is closed.
func CreateAccount(dsn, email, username, password string) (*models.User, error) {
	u, err := handlers.NewAccount(email, username, password)
	if err != nil {
		return nil, err
	}
	database, err := db.Open(dsn)
	if err != nil {
		return nil, fmt.Errorf("open db: %w", err)
	}
	defer database.Close()
	// No mailbox to confirm: the operator vouches for the account.
	u.EmailVerified = true
	if err := database.CreateUserAudited(u, db.AuditEntry{}); err != nil {
		if db.IsUniqueViolation(err) {
			return nil, errNameTaken
		}
		return nil, fmt.Errorf("store account: %w", err)
	}
	return u, nil
}

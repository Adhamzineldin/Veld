package handlers

import (
	"time"

	serverauth "github.com/Adhamzineldin/Veld/registry/internal/server/auth"
	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

// acceptLoginCode checks a sign-in authenticator code for u and records its
// time step. It reports false for a wrong code and for a code that was already
// used, including an older one, so a code can be spent only once.
func (h *AuthHandler) acceptLoginCode(u *models.User, code string) (bool, error) {
	step, ok := serverauth.MatchTOTP(u.TOTPSecret, code, time.Now())
	if !ok {
		return false, nil
	}
	return h.DB.AdvanceTOTPStep(u.ID, step)
}

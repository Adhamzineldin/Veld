package handlers

import (
	"net/http"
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

// twoFactorKey is the limiter bucket of the 2FA failures of one account.
func twoFactorKey(userID string) string { return "2fa-fail|" + userID }

// pendingCodeStep checks the code of a not yet enabled authenticator against
// its pending secret and returns the time step it matched. It answers the
// error itself. A wrong code counts under the account's 2FA failure rule.
func (h *AuthHandler) pendingCodeStep(w http.ResponseWriter, u *models.User, code string) (int64, bool) {
	att := h.Throttle.begin(w, twoFactorKey(u.ID), h.Throttle.Limits.TwoFactorFailed())
	if att == nil {
		return 0, false
	}
	failed := false
	defer att.settle(&failed)
	step, ok := serverauth.MatchTOTP(u.PendingTOTPSecret, code, time.Now())
	if !ok {
		failed = true
		jsonError(w, "invalid code", http.StatusUnauthorized)
		return 0, false
	}
	return step, true
}

package handlers

import (
	"encoding/json"
	"net/http"
	"strings"

	serverauth "github.com/Adhamzineldin/Veld/registry/internal/server/auth"
	"github.com/Adhamzineldin/Veld/registry/internal/server/db"
	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
	"golang.org/x/crypto/bcrypt"
)

// ChangePassword handles POST /api/v1/auth/change-password. It needs the
// current password (and a current authenticator code when two-factor
// authentication is on). Every other session of the user ends; the session
// making the request stays open. Wrong passwords count under the login
// account rule and wrong codes under the 2FA rule, so a stolen session cannot
// guess either without limit.
func (h *AuthHandler) ChangePassword(w http.ResponseWriter, r *http.Request) {
	u := serverauth.GetUser(r)
	if u == nil {
		jsonError(w, "unauthorized", http.StatusUnauthorized)
		return
	}
	var body struct {
		CurrentPassword string `json:"current_password"`
		NewPassword     string `json:"new_password"`
		CurrentCode     string `json:"current_code"`
	}
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		jsonError(w, "invalid request body", http.StatusBadRequest)
		return
	}
	if err := checkPassword(body.NewPassword); err != nil {
		jsonError(w, err.Error(), http.StatusBadRequest)
		return
	}
	fresh, err := h.DB.GetUserByID(u.ID)
	if err != nil || fresh == nil {
		jsonError(w, "unauthorized", http.StatusUnauthorized)
		return
	}
	if !h.proveIdentity(w, fresh, body.CurrentPassword, body.CurrentCode) {
		return
	}
	hash, err := bcrypt.GenerateFromPassword([]byte(body.NewPassword), bcrypt.DefaultCost)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	if err := h.DB.ChangePassword(u.ID, string(hash), serverauth.GetSessionID(r), db.AuditEntry{IP: clientIP(r)}); err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	jsonOK(w, map[string]string{"message": "password changed; other sessions were signed out"})
}

// proveIdentity checks the current password and, with 2FA on, the current
// code. It answers the error itself and returns false when the caller is
// locked out or a proof is wrong. The password bucket is the login account
// bucket, so the failures of login and of this endpoint add up. Both proofs
// are counted before they are checked, and the password comes first, so a
// wrong password never spends a code.
func (h *AuthHandler) proveIdentity(w http.ResponseWriter, u *models.User, password, code string) bool {
	if !h.provePassword(w, u, password) {
		return false
	}
	if !u.TOTPEnabled {
		return true
	}
	return h.proveCode(w, u, code)
}

func (h *AuthHandler) provePassword(w http.ResponseWriter, u *models.User, password string) bool {
	passKey := "login-fail|" + strings.ToLower(strings.TrimSpace(u.Email))
	att := h.Throttle.begin(w, passKey, h.Throttle.Limits.LoginFailed())
	if att == nil {
		return false
	}
	failed := false
	defer att.settle(&failed)
	if bcrypt.CompareHashAndPassword([]byte(u.PasswordHash), []byte(password)) != nil {
		failed = true
		jsonError(w, "incorrect password", http.StatusUnauthorized)
		return false
	}
	return true
}

// proveCode checks and spends a current authenticator code of u, counting a
// wrong or already used one under the account's 2FA failure rule.
func (h *AuthHandler) proveCode(w http.ResponseWriter, u *models.User, code string) bool {
	att := h.Throttle.begin(w, twoFactorKey(u.ID), h.Throttle.Limits.TwoFactorFailed())
	if att == nil {
		return false
	}
	failed := false
	defer att.settle(&failed)
	accepted, err := h.acceptLoginCode(u, code)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return false
	}
	if !accepted {
		failed = true
		jsonError(w, "invalid authenticator code", http.StatusUnauthorized)
		return false
	}
	return true
}

// LogoutAll handles POST /api/v1/auth/logout-all: every session of the user
// ends, including this one. API tokens are not affected.
func (h *AuthHandler) LogoutAll(w http.ResponseWriter, r *http.Request) {
	u := serverauth.GetUser(r)
	if u == nil {
		jsonError(w, "unauthorized", http.StatusUnauthorized)
		return
	}
	if err := h.DB.RevokeAllSessions(u.ID, db.AuditEntry{IP: clientIP(r)}); err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	h.setCookie(w, r, "", -1)
	jsonOK(w, map[string]string{"message": "signed out everywhere"})
}

package handlers

import (
	"encoding/json"
	"net/http"

	serverauth "github.com/Adhamzineldin/Veld/registry/internal/server/auth"
	"github.com/Adhamzineldin/Veld/registry/internal/server/db"
	"golang.org/x/crypto/bcrypt"
)

// ChangePassword handles POST /api/v1/auth/change-password. It needs the
// current password (and a current authenticator code when two-factor
// authentication is on). Every other session of the user ends; the session
// making the request stays open.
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
	if bcrypt.CompareHashAndPassword([]byte(fresh.PasswordHash), []byte(body.CurrentPassword)) != nil {
		jsonError(w, "incorrect password", http.StatusUnauthorized)
		return
	}
	if fresh.TOTPEnabled && !serverauth.VerifyTOTP(fresh.TOTPSecret, body.CurrentCode) {
		jsonError(w, "invalid authenticator code", http.StatusUnauthorized)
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

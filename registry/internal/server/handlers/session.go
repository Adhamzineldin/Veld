package handlers

import (
	"net/http"
	"time"

	serverauth "github.com/Adhamzineldin/Veld/registry/internal/server/auth"
	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

// startSession records a new interactive login for u, sets the session cookie
// and returns the session JWT, which names the recorded session.
func (h *AuthHandler) startSession(w http.ResponseWriter, r *http.Request, u *models.User) (string, error) {
	sid := serverauth.GenerateID()
	if err := h.DB.CreateSession(sid, u.ID, time.Now().UTC().Add(serverauth.SessionTTL)); err != nil {
		return "", err
	}
	jwt, err := serverauth.IssueJWT(u.ID, sid, serverauth.PurposeSession, h.JWTSecret, serverauth.SessionTTL)
	if err != nil {
		return "", err
	}
	h.setSessionCookie(w, r, jwt)
	return jwt, nil
}

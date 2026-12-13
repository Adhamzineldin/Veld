package handlers

import (
	"encoding/json"
	"errors"
	"log"
	"net/http"
	"strings"
	"sync"
	"time"

	serverauth "github.com/Adhamzineldin/Veld/registry/internal/server/auth"
	"github.com/Adhamzineldin/Veld/registry/internal/server/db"
	"github.com/Adhamzineldin/Veld/registry/internal/server/email"
	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
	"golang.org/x/crypto/bcrypt"
)

// AuthHandler handles authentication endpoints.
type AuthHandler struct {
	DB        *db.DB
	Throttle  *Throttle
	JWTSecret string
	Email     email.Config
	BaseURL   string // e.g. "http://localhost:8080" — used for verification links
	// Registration says who may create an account. Its zero value is closed.
	Registration Registration
}

type registerBody struct {
	Email    string `json:"email"`
	Username string `json:"username"`
	Password string `json:"password"`
}

type loginBody struct {
	Email    string `json:"email"`
	Password string `json:"password"`
}

// Register handles POST /api/v1/auth/register
func (h *AuthHandler) Register(w http.ResponseWriter, r *http.Request) {
	if !h.Throttle.take(w, h.Throttle.clientKey(r, "register"), h.Throttle.Limits.RegisterIP()) {
		return
	}
	if err := h.Registration.CheckMode(); err != nil {
		jsonError(w, err.Error(), http.StatusForbidden)
		return
	}
	var body registerBody
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		jsonError(w, "invalid request body", http.StatusBadRequest)
		return
	}
	emailAddr, username, err := normalizeRegistration(body.Email, body.Username, body.Password)
	if err != nil {
		jsonError(w, err.Error(), http.StatusBadRequest)
		return
	}
	if err := h.Registration.CheckEmail(emailAddr); err != nil {
		jsonError(w, err.Error(), http.StatusForbidden)
		return
	}
	// A friendly answer for a taken name; the case-insensitive unique indexes
	// decide a race between two registrations.
	taken, err := h.nameTaken(emailAddr, username)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	if taken {
		jsonError(w, "email or username already taken", http.StatusConflict)
		return
	}

	u, err := newAccount(emailAddr, username, body.Password)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	if err := h.DB.CreateUser(u); err != nil {
		if db.IsUniqueViolation(err) {
			jsonError(w, "email or username already taken", http.StatusConflict)
			return
		}
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}

	h.sendVerificationIfConfigured(u)

	jwt, err := h.startSession(w, r, u)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	jsonCreated(w, map[string]interface{}{"user": u, "token": jwt})
}

// Login handles POST /api/v1/auth/login
func (h *AuthHandler) Login(w http.ResponseWriter, r *http.Request) {
	if !h.Throttle.take(w, h.Throttle.clientKey(r, "login"), h.Throttle.Limits.LoginIP()) {
		return
	}
	var body loginBody
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		jsonError(w, "invalid request body", http.StatusBadRequest)
		return
	}

	failKey := "login-fail|" + strings.ToLower(strings.TrimSpace(body.Email))
	att := h.Throttle.begin(w, failKey, h.Throttle.Limits.LoginFailed())
	if att == nil {
		return
	}
	failed := false
	defer att.settle(&failed)
	u, err := h.DB.GetUserByEmail(body.Email)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	if !passwordMatches(u, body.Password) {
		failed = true
		jsonError(w, "invalid credentials", http.StatusUnauthorized)
		return
	}

	// If TOTP is enabled, return partial session requiring second factor
	if u.TOTPEnabled {
		partial, err := serverauth.IssueJWT(u.ID, "", serverauth.PurposeSecondFactor, h.JWTSecret, serverauth.SecondFactorTTL)
		if err != nil {
			jsonError(w, "server error", http.StatusInternalServerError)
			return
		}
		jsonOK(w, map[string]interface{}{
			"totp_required": true,
			"partial":       partial,
		})
		return
	}

	jwt, err := h.startSession(w, r, u)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	jsonOK(w, map[string]interface{}{"user": u, "token": jwt})
}

// TOTPLogin handles POST /api/v1/auth/totp-login — step 2 of 2FA
func (h *AuthHandler) TOTPLogin(w http.ResponseWriter, r *http.Request) {
	var body struct {
		Partial string `json:"partial"` // short-lived JWT from Login step
		Code    string `json:"code"`    // 6-digit TOTP code
	}
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		jsonError(w, "invalid request body", http.StatusBadRequest)
		return
	}
	claims, err := serverauth.VerifyJWT(body.Partial, h.JWTSecret, serverauth.PurposeSecondFactor)
	if err != nil {
		jsonError(w, "session expired — please log in again", http.StatusUnauthorized)
		return
	}
	if changed, err := h.DB.CredentialsChangedAt(claims.Sub); err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	} else if claims.Iat <= changed {
		// The password changed or the user signed out everywhere after this
		// token was issued.
		jsonError(w, "session expired — please log in again", http.StatusUnauthorized)
		return
	}
	att := h.Throttle.begin(w, twoFactorKey(claims.Sub), h.Throttle.Limits.TwoFactorFailed())
	if att == nil {
		return
	}
	failed := false
	defer att.settle(&failed)
	u, err := h.DB.GetUserByID(claims.Sub)
	if err != nil || u == nil {
		jsonError(w, "unauthorized", http.StatusUnauthorized)
		return
	}
	accepted := false
	if u.TOTPEnabled { // never spend a step for an account without 2FA
		if accepted, err = h.acceptLoginCode(u, body.Code); err != nil {
			jsonError(w, "server error", http.StatusInternalServerError)
			return
		}
	}
	if !accepted {
		failed = true
		jsonError(w, "invalid authenticator code", http.StatusUnauthorized)
		return
	}
	jwt, err := h.startSession(w, r, u)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	jsonOK(w, map[string]interface{}{"user": u, "token": jwt})
}

// Logout handles POST /api/v1/auth/logout
func (h *AuthHandler) Logout(w http.ResponseWriter, r *http.Request) {
	if sid := serverauth.SessionIDFromRequest(r, h.JWTSecret); sid != "" {
		if err := h.DB.RevokeSession(sid); err != nil {
			jsonError(w, "server error", http.StatusInternalServerError)
			return
		}
	}
	h.setCookie(w, r, "", -1)
	jsonOK(w, map[string]string{"message": "logged out"})
}

// Me handles GET /api/v1/auth/me
func (h *AuthHandler) Me(w http.ResponseWriter, r *http.Request) {
	u := serverauth.GetUser(r)
	if u == nil {
		jsonError(w, "unauthorized", http.StatusUnauthorized)
		return
	}
	jsonOK(w, u)
}

// ── TOTP 2FA ──────────────────────────────────────────────────────────────────

// SetupTOTP handles POST /api/v1/auth/setup-totp
// Generates a pending secret and returns the otpauth URI for QR display.
// It needs the account password in the body ({"password": "..."}): a missing
// one is 400, a wrong one 401 and counts as a failed sign-in.
func (h *AuthHandler) SetupTOTP(w http.ResponseWriter, r *http.Request) {
	u := serverauth.GetUser(r)
	if u == nil {
		jsonError(w, "unauthorized", http.StatusUnauthorized)
		return
	}
	var body struct {
		Password string `json:"password"`
	}
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil || body.Password == "" {
		jsonError(w, "password is required to turn two-factor authentication on", http.StatusBadRequest)
		return
	}
	fresh, err := h.DB.GetUserByID(u.ID)
	if err != nil || fresh == nil {
		jsonError(w, "unauthorized", http.StatusUnauthorized)
		return
	}
	if !h.provePassword(w, fresh, body.Password) {
		return
	}
	secret, err := serverauth.GenerateTOTPSecret()
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	if err := h.DB.SetPendingTOTPSecret(u.ID, secret); err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	issuer := "Veld Registry"
	uri := serverauth.OTPAuthURI(secret, u.Username, issuer)
	jsonOK(w, map[string]string{
		"secret": secret,
		"uri":    uri,
	})
}

// ConfirmTOTP handles POST /api/v1/auth/confirm-totp
// Verifies a TOTP code against the pending secret, then enables TOTP.
func (h *AuthHandler) ConfirmTOTP(w http.ResponseWriter, r *http.Request) {
	u := serverauth.GetUser(r)
	if u == nil {
		jsonError(w, "unauthorized", http.StatusUnauthorized)
		return
	}
	var body struct {
		Code string `json:"code"`
		// Needed only when two-factor authentication is already on.
		Password    string `json:"password"`
		CurrentCode string `json:"current_code"`
	}
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil || body.Code == "" {
		jsonError(w, "code is required", http.StatusBadRequest)
		return
	}
	if body.Password == "" {
		jsonError(w, "password is required to turn two-factor authentication on", http.StatusBadRequest)
		return
	}
	// Re-fetch to get pending secret (context user may be stale)
	fresh, err := h.DB.GetUserByID(u.ID)
	if err != nil || fresh == nil || fresh.PendingTOTPSecret == "" {
		jsonError(w, "no pending TOTP setup — call /api/v1/auth/setup-totp first", http.StatusBadRequest)
		return
	}
	if !h.provePassword(w, fresh, body.Password) {
		return
	}
	pendingStep, ok := h.pendingCodeStep(w, fresh, body.Code)
	if !ok {
		return
	}
	if err := requireReplaceProof(fresh, body.Password, body.CurrentCode); err != nil {
		jsonError(w, err.Error(), http.StatusBadRequest)
		return
	}
	if fresh.TOTPEnabled && !h.proveCode(w, fresh, body.CurrentCode) {
		return
	}
	if err := h.DB.ConfirmTOTP(u.ID, pendingStep, db.AuditEntry{IP: clientIP(r)}); err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	jsonOK(w, map[string]string{"message": "two-factor authentication enabled"})
}

// DisableTOTP handles DELETE /api/v1/auth/totp
// Requires the password and, while 2FA is on, a current authenticator code.
func (h *AuthHandler) DisableTOTP(w http.ResponseWriter, r *http.Request) {
	u := serverauth.GetUser(r)
	if u == nil {
		jsonError(w, "unauthorized", http.StatusUnauthorized)
		return
	}
	var body struct {
		Password    string `json:"password"`
		CurrentCode string `json:"current_code"`
	}
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil || body.Password == "" {
		jsonError(w, "password is required", http.StatusBadRequest)
		return
	}
	fresh, err := h.DB.GetUserByID(u.ID)
	if err != nil || fresh == nil {
		jsonError(w, "unauthorized", http.StatusUnauthorized)
		return
	}
	if fresh.TOTPEnabled && body.CurrentCode == "" {
		jsonError(w, "current_code is required to turn two-factor authentication off", http.StatusBadRequest)
		return
	}
	if !h.proveIdentity(w, fresh, body.Password, body.CurrentCode) {
		return
	}
	if err := h.DB.DisableTOTP(u.ID, db.AuditEntry{IP: clientIP(r)}); err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	jsonOK(w, map[string]string{"message": "two-factor authentication disabled"})
}

// ── Email verification ─────────────────────────────────────────────────────────

// VerifyEmail handles POST /api/v1/auth/verify-email
func (h *AuthHandler) VerifyEmail(w http.ResponseWriter, r *http.Request) {
	var body struct {
		Token string `json:"token"`
	}
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil || body.Token == "" {
		jsonError(w, "token is required", http.StatusBadRequest)
		return
	}
	userID, expiresAt, err := h.DB.GetEmailVerificationToken(body.Token)
	if err != nil || userID == "" {
		jsonError(w, "invalid or expired verification link", http.StatusBadRequest)
		return
	}
	if time.Now().After(expiresAt) {
		h.DB.DeleteEmailVerificationToken(body.Token)
		jsonError(w, "verification link has expired — please request a new one", http.StatusBadRequest)
		return
	}
	if err := h.DB.SetEmailVerified(userID); err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	h.DB.DeleteEmailVerificationToken(body.Token)

	// Send welcome email
	u, _ := h.DB.GetUserByID(userID)
	if u != nil && h.Email.Enabled() {
		log.Printf("[email] verify-email: sending welcome email to user %s", u.ID)
		go func() {
			if err := email.Send(h.Email, u.Email, "Welcome to Veld Registry!", email.WelcomeEmail(u.Username)); err != nil {
				log.Printf("[email] ERROR sending welcome email to user %s: %v", u.ID, err)
			}
		}()
	}

	jsonOK(w, map[string]string{"message": "email verified"})
}

// ResendVerification handles POST /api/v1/auth/resend-verification
func (h *AuthHandler) ResendVerification(w http.ResponseWriter, r *http.Request) {
	u := serverauth.GetUser(r)
	if u == nil {
		log.Printf("[email] resend-verification: no authenticated user")
		jsonError(w, "unauthorized", http.StatusUnauthorized)
		return
	}
	log.Printf("[email] resend-verification: user=%s emailVerified=%v", u.ID, u.EmailVerified)
	if u.EmailVerified {
		log.Printf("[email] resend-verification: email already verified for user %s — rejecting", u.ID)
		jsonError(w, "email already verified", http.StatusBadRequest)
		return
	}
	if !h.Email.Enabled() {
		log.Printf("[email] resend-verification: SMTP not configured (host=%q) — returning 503", h.Email.Host)
		jsonError(w, "email not configured on this registry", http.StatusServiceUnavailable)
		return
	}
	if !h.Throttle.take(w, "resend|"+u.ID, h.Throttle.Limits.ResendVerificationRule()) {
		return
	}
	log.Printf("[email] resend-verification: dispatching verification email for user %s", u.ID)
	go h.sendVerificationEmail(u)
	jsonOK(w, map[string]string{"message": "verification email sent"})
}

func (h *AuthHandler) sendVerificationEmail(u *models.User) {
	log.Printf("[email] sendVerificationEmail called for user=%s", u.ID)

	if !h.Email.Enabled() {
		log.Printf("[email] SMTP not configured — skipping verification email for user %s", u.ID)
		return
	}
	log.Printf("[email] SMTP config: host=%s port=%d",
		h.Email.Host, h.Email.Port)

	tok := serverauth.GenerateID() + serverauth.GenerateID() // 256 random bits, hex
	expiresAt := time.Now().Add(24 * time.Hour)
	if err := h.DB.CreateEmailVerificationToken(tok, u.ID, expiresAt); err != nil {
		log.Printf("[email] ERROR creating verification token for user %s: %v", u.ID, err)
		return
	}
	log.Printf("[email] verification token created for user %s (expires %s)", u.ID, expiresAt.Format(time.RFC3339))

	base := strings.TrimRight(h.BaseURL, "/")
	if base == "" {
		base = "http://localhost:8080"
	}
	verifyURL := base + "/#/verify-email?token=" + tok
	log.Printf("[email] sending verification email to user %s", u.ID)

	if err := email.Send(h.Email, u.Email, "Verify your Veld Registry email", email.VerificationEmail(u.Username, verifyURL)); err != nil {
		log.Printf("[email] ERROR sending to user %s: %v", u.ID, err)
	} else {
		log.Printf("[email] verification email sent successfully to user %s", u.ID)
	}
}

func (h *AuthHandler) setSessionCookie(w http.ResponseWriter, r *http.Request, jwt string) {
	h.setCookie(w, r, jwt, int(serverauth.SessionTTL.Seconds()))
}

// setCookie writes the session cookie (maxAge -1 clears it). It is Secure
// whenever the registry is served over https (its public base URL, or this
// request), so the browser never sends the session over plain http.
func (h *AuthHandler) setCookie(w http.ResponseWriter, r *http.Request, value string, maxAge int) {
	http.SetCookie(w, &http.Cookie{
		Name:     serverauth.SessionCookie,
		Value:    value,
		MaxAge:   maxAge,
		Path:     "/",
		HttpOnly: true,
		Secure:   r.TLS != nil || strings.HasPrefix(strings.ToLower(h.BaseURL), "https://"),
		SameSite: http.SameSiteLaxMode,
	})
}

// ── Token endpoints ────────────────────────────────────────────────────────────

type createTokenBody struct {
	Name    string   `json:"name"`
	Scopes  []string `json:"scopes"`
	OrgID   string   `json:"org_id"`
	ExpDays int      `json:"expires_days"` // 0 = never
}

// requestedGrant turns the request body into the grant it asks for; the
// status is the HTTP status to answer with when err is not nil.
func requestedGrant(body createTokenBody, now time.Time) (serverauth.TokenGrant, int, error) {
	scopes, err := serverauth.ParseScopes(body.Scopes)
	if err != nil {
		return serverauth.TokenGrant{}, http.StatusBadRequest, err
	}
	if body.ExpDays < 0 {
		return serverauth.TokenGrant{}, http.StatusBadRequest, errors.New("expires_days cannot be negative")
	}
	grant := serverauth.TokenGrant{Scopes: scopes, OrgID: body.OrgID}
	if body.ExpDays > 0 {
		// PostgreSQL keeps microseconds; round so the response shows what is stored.
		exp := now.AddDate(0, 0, body.ExpDays).Truncate(time.Microsecond)
		grant.ExpiresAt = &exp
	}
	return grant, 0, nil
}

func scopeNames(scopes []serverauth.Scope) []string {
	names := make([]string, len(scopes))
	for i, s := range scopes {
		names[i] = string(s)
	}
	return names
}

// CreateToken handles POST /api/v1/tokens. A session may create any token its
// user may hold; an admin-scoped API token only one no stronger than itself,
// which is deleted together with it (F-REG-03, auth.LimitToParent).
func (h *AuthHandler) CreateToken(w http.ResponseWriter, r *http.Request) {
	u := serverauth.GetUser(r)
	if u == nil {
		jsonError(w, "unauthorized", http.StatusUnauthorized)
		return
	}
	if !h.Throttle.take(w, "tokens|"+u.ID, h.Throttle.Limits.TokensPerUser()) {
		return
	}
	var body createTokenBody
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		jsonError(w, "invalid body", http.StatusBadRequest)
		return
	}
	if body.Name == "" {
		jsonError(w, "name is required", http.StatusBadRequest)
		return
	}
	now := time.Now().UTC()
	grant, status, err := requestedGrant(body, now)
	if err != nil {
		jsonError(w, err.Error(), status)
		return
	}
	parent := serverauth.GetToken(r)
	if grant, err = serverauth.LimitToParent(parent, grant); err != nil {
		jsonError(w, err.Error(), http.StatusForbidden)
		return
	}
	if grant.OrgID != "" {
		member, err := h.DB.GetOrgMember(grant.OrgID, u.ID)
		if err != nil {
			jsonError(w, "server error", http.StatusInternalServerError)
			return
		}
		if member == nil {
			jsonError(w, "you can only bind a token to an organization you belong to", http.StatusForbidden)
			return
		}
	}

	plain, hash, err := serverauth.GenerateToken()
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}

	tok := &models.Token{
		ID:        serverauth.GenerateID(),
		UserID:    u.ID,
		OrgID:     grant.OrgID,
		Name:      body.Name,
		TokenHash: hash,
		Scopes:    scopeNames(grant.Scopes),
		ExpiresAt: grant.ExpiresAt,
		CreatedAt: now,
	}
	if parent != nil {
		tok.ParentID = parent.ID
	}

	if err := h.DB.CreateToken(tok, db.AuditEntry{IP: clientIP(r)}); err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	tok.PlainToken = plain
	jsonCreated(w, tok)
}

// ListTokens handles GET /api/v1/tokens
func (h *AuthHandler) ListTokens(w http.ResponseWriter, r *http.Request) {
	u := serverauth.GetUser(r)
	if u == nil {
		jsonError(w, "unauthorized", http.StatusUnauthorized)
		return
	}
	var tokens []*models.Token
	var err error
	if parent := serverauth.GetToken(r); parent != nil {
		tokens, err = h.DB.ListChildTokens(u.ID, parent.ID)
	} else {
		tokens, err = h.DB.ListTokensForUser(u.ID)
	}
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	if tokens == nil {
		tokens = []*models.Token{}
	}
	jsonOK(w, tokens)
}

// DeleteToken handles DELETE /api/v1/tokens/{id}
func (h *AuthHandler) DeleteToken(w http.ResponseWriter, r *http.Request) {
	u := serverauth.GetUser(r)
	if u == nil {
		jsonError(w, "unauthorized", http.StatusUnauthorized)
		return
	}
	id := r.PathValue("id")
	var err error
	if parent := serverauth.GetToken(r); parent != nil {
		err = h.DB.DeleteChildToken(id, u.ID, parent.ID, db.AuditEntry{IP: clientIP(r)})
	} else {
		err = h.DB.DeleteToken(id, u.ID, db.AuditEntry{IP: clientIP(r)})
	}
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	jsonNoContent(w)
}

// Stats handles GET /api/v1/stats
func (h *AuthHandler) Stats(w http.ResponseWriter, r *http.Request) {
	s, err := h.DB.GetStats()
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return
	}
	jsonOK(w, s)
}

// requireReplaceProof says what a request must carry to replace an active second
// factor: with TOTP on, a session alone (which a stolen cookie gives) is not
// enough, the caller must also give the account password and a current code
// from the existing authenticator, the same proof that turning TOTP off needs.
// It only checks that both are present; proveIdentity checks them.
func requireReplaceProof(u *models.User, password, currentCode string) error {
	if u.TOTPEnabled && (password == "" || currentCode == "") {
		return errors.New("two-factor authentication is on: password and current_code are required to replace it")
	}
	return nil
}

// dummyHash is compared against when the email is unknown, so a login for an
// unknown address costs the same bcrypt work as one for a real account and
// its timing does not reveal which addresses have accounts.
var dummyHash = sync.OnceValue(func() []byte {
	h, err := bcrypt.GenerateFromPassword([]byte("veld-registry-timing-equaliser"), bcrypt.DefaultCost)
	if err != nil {
		return nil // CompareHashAndPassword then fails fast; logins still fail correctly
	}
	return h
})

// WarmUp computes the dummy hash, so the first login for an unknown email
// after start-up costs the same as any other. Call it once at start-up.
func WarmUp() { dummyHash() }

// passwordMatches reports whether password is u's password. u nil (unknown
// email) always fails, after the same bcrypt work as a real comparison.
func passwordMatches(u *models.User, password string) bool {
	if u == nil {
		_ = bcrypt.CompareHashAndPassword(dummyHash(), []byte(password))
		return false
	}
	return bcrypt.CompareHashAndPassword([]byte(u.PasswordHash), []byte(password)) == nil
}

// nameTaken reports whether the email address or the username already belongs
// to an account. The unique indexes still decide a race between two sign-ups.
func (h *AuthHandler) nameTaken(emailAddr, username string) (bool, error) {
	byEmail, err := h.DB.GetUserByEmail(emailAddr)
	if err != nil {
		return false, err
	}
	if byEmail != nil {
		return true, nil
	}
	byName, err := h.DB.GetUserByUsername(username)
	return byName != nil, err
}

// sendVerificationIfConfigured emails the verification link to a new account
// when SMTP is set up, without blocking the sign-up. The log names the account
// by ID, never by address.
func (h *AuthHandler) sendVerificationIfConfigured(u *models.User) {
	if !h.Email.Enabled() {
		log.Printf("[email] register: SMTP not configured, no verification email for user %s", u.ID)
		return
	}
	log.Printf("[email] register: dispatching verification email for user %s", u.ID)
	go h.sendVerificationEmail(u)
}

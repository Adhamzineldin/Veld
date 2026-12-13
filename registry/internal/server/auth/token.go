// Package auth handles token generation, hashing and JWT session cookies.
package auth

import (
	"crypto/hmac"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"strings"
	"time"
)

const tokenPrefix = "vtk_"

// GenerateToken creates a new plain-text API token (vtk_<32 random bytes base64url>).
func GenerateToken() (plain, hash string, err error) {
	b := make([]byte, 32)
	if _, err = rand.Read(b); err != nil {
		return
	}
	plain = tokenPrefix + base64.RawURLEncoding.EncodeToString(b)
	hash = HashToken(plain)
	return
}

// HashToken returns the SHA-256 hex digest of a plain token for DB storage.
func HashToken(plain string) string {
	sum := sha256.Sum256([]byte(plain))
	return hex.EncodeToString(sum[:])
}

// GenerateID creates a random 16-byte hex ID.
func GenerateID() string {
	b := make([]byte, 16)
	// Since Go 1.24 crypto/rand.Read never returns an error: it fills b or
	// stops the program, so an ID is never built from missing randomness.
	_, _ = rand.Read(b)
	return hex.EncodeToString(b)
}

// ── Minimal HMAC-SHA256 JWT (no external library) ─────────────────────────────

// Purpose says what a JWT may be used for. A token is accepted only where its
// purpose is expected, so the short-lived token issued between the password
// and the TOTP step can never act as a session (F-REG-01).
type Purpose string

const (
	// PurposeSession authenticates API and browser requests.
	PurposeSession Purpose = "session"
	// PurposeSecondFactor is only accepted by the TOTP login step.
	PurposeSecondFactor Purpose = "second-factor"
)

// Lifetimes of issued JWTs.
const (
	SessionTTL      = 7 * 24 * time.Hour
	SecondFactorTTL = 5 * time.Minute
)

const jwtAlgorithm = "HS256"

// JWT verification errors, matched with errors.Is.
var (
	ErrMalformedToken = errors.New("malformed token")
	ErrBadSignature   = errors.New("invalid token signature")
	ErrTokenExpired   = errors.New("token expired")
	ErrWrongPurpose   = errors.New("token not valid for this use")
	ErrNoSession      = errors.New("token is not bound to a login session; log in again")
)

type jwtHeader struct {
	Alg string `json:"alg"`
	Typ string `json:"typ"`
}

// JWTClaims are the claims Veld signs.
type JWTClaims struct {
	Sub     string  `json:"sub"`           // user ID
	Sid     string  `json:"sid,omitempty"` // login session ID, set on session tokens
	Purpose Purpose `json:"purpose"`
	Exp     int64   `json:"exp"` // unix timestamp
	Iat     int64   `json:"iat"`
}

// IssueJWT creates a signed JWT for userID that is valid only for purpose.
// A session token names its login session in sessionID; a second-factor
// token passes "".
func IssueJWT(userID, sessionID string, purpose Purpose, secret string, ttl time.Duration) (string, error) {
	hdr, err := json.Marshal(jwtHeader{Alg: jwtAlgorithm, Typ: "JWT"})
	if err != nil {
		return "", err
	}
	now := time.Now().UTC()
	claims, err := json.Marshal(JWTClaims{Sub: userID, Sid: sessionID, Purpose: purpose, Iat: now.Unix(), Exp: now.Add(ttl).Unix()})
	if err != nil {
		return "", err
	}
	h := base64.RawURLEncoding.EncodeToString(hdr)
	p := base64.RawURLEncoding.EncodeToString(claims)
	return h + "." + p + "." + jwtSign(h+"."+p, secret), nil
}

// VerifyJWT checks the signature, algorithm, expiry and purpose of token.
// Tokens issued before purposes existed have none and are rejected, which
// means users log in again once after this change.
func VerifyJWT(token, secret string, want Purpose) (*JWTClaims, error) {
	parts := strings.Split(token, ".")
	if len(parts) != 3 {
		return nil, ErrMalformedToken
	}
	if !hmac.Equal([]byte(parts[2]), []byte(jwtSign(parts[0]+"."+parts[1], secret))) {
		return nil, ErrBadSignature
	}
	var hdr jwtHeader
	if err := decodeSegment(parts[0], &hdr); err != nil || hdr.Alg != jwtAlgorithm {
		return nil, ErrMalformedToken
	}
	var claims JWTClaims
	if err := decodeSegment(parts[1], &claims); err != nil || claims.Sub == "" {
		return nil, ErrMalformedToken
	}
	if time.Now().Unix() > claims.Exp {
		return nil, ErrTokenExpired
	}
	if claims.Purpose != want {
		return nil, fmt.Errorf("%w: issued for %q", ErrWrongPurpose, claims.Purpose)
	}
	if want == PurposeSession && claims.Sid == "" {
		return nil, ErrNoSession
	}
	return &claims, nil
}

func decodeSegment(segment string, v any) error {
	raw, err := base64.RawURLEncoding.DecodeString(segment)
	if err != nil {
		return err
	}
	return json.Unmarshal(raw, v)
}

func jwtSign(payload, secret string) string {
	mac := hmac.New(sha256.New, []byte(secret))
	mac.Write([]byte(payload)) // hash.Hash.Write never returns an error
	return base64.RawURLEncoding.EncodeToString(mac.Sum(nil))
}

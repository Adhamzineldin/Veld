package auth

import (
	"crypto/hmac"
	"crypto/rand"
	"crypto/sha1"
	"encoding/base32"
	"encoding/binary"
	"fmt"
	"math"
	"net/url"
	"time"
)

// totpStep is the length of one TOTP time step.
const totpStep = 30

// GenerateTOTPSecret creates a new random base32-encoded TOTP secret (160-bit).
func GenerateTOTPSecret() (string, error) {
	b := make([]byte, 20)
	if _, err := rand.Read(b); err != nil {
		return "", err
	}
	return base32.StdEncoding.WithPadding(base32.NoPadding).EncodeToString(b), nil
}

// MatchTOTP finds the time step a 6-digit code was generated in, looking one
// step either side of now. ok is false when the code matches none of them.
// Callers that accept a code record step, so the code cannot be used twice.
func MatchTOTP(secret, code string, now time.Time) (step int64, ok bool) {
	current := now.Unix() / totpStep
	for _, offset := range []int64{-1, 0, 1} {
		s := current + offset
		c, err := totpAt(secret, s*totpStep)
		if err == nil && hmac.Equal([]byte(c), []byte(code)) {
			return s, true
		}
	}
	return 0, false
}

// VerifyTOTP reports whether code is valid now, within the same ±1 step window.
// It does not stop a code from being reused; sign-in uses MatchTOTP and records the step.
func VerifyTOTP(secret, code string) bool {
	_, ok := MatchTOTP(secret, code, time.Now())
	return ok
}

// CurrentTOTP returns the current 6-digit TOTP code (for testing).
func CurrentTOTP(secret string) (string, error) {
	return totpAt(secret, time.Now().Unix())
}

// CodeAt returns the 6-digit TOTP code of the step that contains t (for testing).
func CodeAt(secret string, t time.Time) (string, error) {
	return totpAt(secret, t.Unix())
}

func totpAt(secret string, t int64) (string, error) {
	key, err := base32.StdEncoding.WithPadding(base32.NoPadding).DecodeString(secret)
	if err != nil {
		return "", err
	}
	counter := uint64(math.Floor(float64(t) / totpStep))
	buf := make([]byte, 8)
	binary.BigEndian.PutUint64(buf, counter)
	mac := hmac.New(sha1.New, key)
	mac.Write(buf)
	h := mac.Sum(nil)
	offset := h[len(h)-1] & 0x0f
	code := binary.BigEndian.Uint32(h[offset:offset+4]) & 0x7fffffff
	return fmt.Sprintf("%06d", code%1_000_000), nil
}

// OTPAuthURI returns the otpauth:// URI used to generate QR codes.
func OTPAuthURI(secret, username, issuer string) string {
	return fmt.Sprintf(
		"otpauth://totp/%s:%s?secret=%s&issuer=%s&algorithm=SHA1&digits=6&period=30",
		url.PathEscape(issuer),
		url.PathEscape(username),
		secret,
		url.QueryEscape(issuer),
	)
}

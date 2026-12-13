// Package secretbox encrypts the two-factor secrets kept in the database with
// AES-256-GCM under a key the operator sets separately from the database.
package secretbox

import (
	"crypto/aes"
	"crypto/cipher"
	"crypto/rand"
	"encoding/base64"
	"encoding/hex"
	"errors"
	"fmt"
	"strings"
)

// Prefix starts every encrypted value. A plain TOTP secret is base32
// (A-Z, 2-7), which never holds ':' or lower-case letters, so a stored value
// is told apart from a plain one by this prefix alone. The "v1" is the format
// version: a later format gets its own prefix.
const Prefix = "enc:v1:"

// KeyBytes is the key size: AES-256.
const KeyBytes = 32

// Errors a caller can match with errors.Is.
var (
	ErrNoKey    = errors.New("the value is encrypted but no TOTP key is set")
	ErrWrongKey = errors.New("the value cannot be decrypted with this TOTP key")
)

// Box seals and opens values. A nil *Box is the "no key set" state: it leaves
// plain values alone and cannot open encrypted ones.
type Box struct{ aead cipher.AEAD }

// ParseKey reads a key written as 64 hexadecimal characters or as base64
// (standard or URL alphabet, padded or not) of exactly 32 bytes.
func ParseKey(s string) ([]byte, error) {
	s = strings.TrimSpace(s)
	if len(s) == 2*KeyBytes {
		if key, err := hex.DecodeString(s); err == nil {
			return key, nil
		}
	}
	for _, enc := range []*base64.Encoding{base64.StdEncoding, base64.RawStdEncoding, base64.URLEncoding, base64.RawURLEncoding} {
		if key, err := enc.DecodeString(s); err == nil && len(key) == KeyBytes {
			return key, nil
		}
	}
	return nil, fmt.Errorf("the TOTP key must be %d bytes written as base64 or as %d hexadecimal characters (generate one with: openssl rand -base64 32)", KeyBytes, 2*KeyBytes)
}

// New builds a Box from a key given as text (see ParseKey). An empty key is
// no key: it returns a nil Box and no error.
func New(key string) (*Box, error) {
	if strings.TrimSpace(key) == "" {
		return nil, nil
	}
	raw, err := ParseKey(key)
	if err != nil {
		return nil, err
	}
	block, err := aes.NewCipher(raw)
	if err != nil {
		return nil, err
	}
	aead, err := cipher.NewGCM(block)
	if err != nil {
		return nil, err
	}
	return &Box{aead: aead}, nil
}

// IsEncrypted reports whether v is a value Seal made.
func IsEncrypted(v string) bool { return strings.HasPrefix(v, Prefix) }

// Seal encrypts plain for the account owner. The owner ID is authenticated
// with the value, so a ciphertext copied to another account does not open. An
// empty value and a nil Box stay as they are.
func (b *Box) Seal(owner, plain string) (string, error) {
	if b == nil || plain == "" {
		return plain, nil
	}
	nonce := make([]byte, b.aead.NonceSize())
	if _, err := rand.Read(nonce); err != nil {
		return "", err
	}
	sealed := b.aead.Seal(nonce, nonce, []byte(plain), []byte(owner))
	return Prefix + base64.RawStdEncoding.EncodeToString(sealed), nil
}

// Open returns the plain value of v. A value that is not encrypted is
// returned as it is. An encrypted one needs the key it was sealed with.
func (b *Box) Open(owner, v string) (string, error) {
	if !IsEncrypted(v) {
		return v, nil
	}
	if b == nil {
		return "", ErrNoKey
	}
	raw, err := base64.RawStdEncoding.DecodeString(strings.TrimPrefix(v, Prefix))
	if err != nil || len(raw) < b.aead.NonceSize() {
		return "", ErrWrongKey
	}
	n := b.aead.NonceSize()
	plain, err := b.aead.Open(nil, raw[:n], raw[n:], []byte(owner))
	if err != nil {
		return "", ErrWrongKey
	}
	return string(plain), nil
}

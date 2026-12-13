package auth

import (
	"encoding/base64"
	"errors"
	"strings"
	"testing"
	"time"
)

const testSecret = "0123456789abcdef0123456789abcdef"

func TestVerifyJWT(t *testing.T) {
	session, err := IssueJWT("u1", "s1", PurposeSession, testSecret, time.Hour)
	if err != nil {
		t.Fatal(err)
	}
	secondFactor, err := IssueJWT("u1", "", PurposeSecondFactor, testSecret, time.Hour)
	if err != nil {
		t.Fatal(err)
	}
	expired, err := IssueJWT("u1", "s1", PurposeSession, testSecret, -time.Minute)
	if err != nil {
		t.Fatal(err)
	}
	parts := strings.Split(session, ".")
	noneAlg := base64.RawURLEncoding.EncodeToString([]byte(`{"alg":"none","typ":"JWT"}`)) + "." + parts[1] + "."
	legacyClaims := base64.RawURLEncoding.EncodeToString([]byte(`{"sub":"u1","exp":9999999999,"iat":1}`))
	legacy := parts[0] + "." + legacyClaims + "." + jwtSign(parts[0]+"."+legacyClaims, testSecret)

	cases := []struct {
		name  string
		token string
		want  Purpose
		err   error
	}{
		{"session used as session", session, PurposeSession, nil},
		{"second-factor token used as session (F-REG-01)", secondFactor, PurposeSession, ErrWrongPurpose},
		{"session used as second factor", session, PurposeSecondFactor, ErrWrongPurpose},
		{"second-factor token at the TOTP step", secondFactor, PurposeSecondFactor, nil},
		{"expired", expired, PurposeSession, ErrTokenExpired},
		{"legacy token without purpose", legacy, PurposeSession, ErrWrongPurpose},
		{"alg none", noneAlg, PurposeSession, ErrBadSignature},
		{"wrong secret", session[:len(session)-2] + "xx", PurposeSession, ErrBadSignature},
		{"not a JWT", "abc", PurposeSession, ErrMalformedToken},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			claims, err := VerifyJWT(tc.token, testSecret, tc.want)
			if tc.err == nil {
				if err != nil || claims.Sub != "u1" {
					t.Fatalf("VerifyJWT = %+v, %v; want user u1", claims, err)
				}
				return
			}
			if !errors.Is(err, tc.err) {
				t.Fatalf("VerifyJWT error = %v, want %v", err, tc.err)
			}
		})
	}
}

func TestParseScopes(t *testing.T) {
	got, err := ParseScopes(nil)
	if err != nil || len(got) != 1 || got[0] != ScopeRead {
		t.Fatalf("ParseScopes(nil) = %v, %v; want [read]", got, err)
	}
	got, err = ParseScopes([]string{"write", "write", "read"})
	if err != nil || len(got) != 2 {
		t.Fatalf("ParseScopes(dupes) = %v, %v; want 2 unique scopes", got, err)
	}
	if _, err := ParseScopes([]string{"read", "superuser"}); !errors.Is(err, ErrUnknownScope) {
		t.Fatalf("ParseScopes(unknown) = %v, want %v", err, ErrUnknownScope)
	}
}

func TestSessionTokenWithoutSessionIDIsRefused(t *testing.T) {
	noSession, err := IssueJWT("u1", "", PurposeSession, testSecret, time.Hour)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := VerifyJWT(noSession, testSecret, PurposeSession); !errors.Is(err, ErrNoSession) {
		t.Fatalf("VerifyJWT error = %v, want ErrNoSession", err)
	}
}

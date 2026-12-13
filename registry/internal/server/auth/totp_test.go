package auth

import (
	"testing"
	"time"
)

const totpTestSecret = "JBSWY3DPEHPK3PXP"

func TestMatchTOTPFindsTheStepOfTheCode(t *testing.T) {
	now := time.Date(2026, 12, 13, 9, 0, 15, 0, time.UTC)
	cur := now.Unix() / 30
	for _, c := range []struct {
		name string
		at   time.Time
		want int64
		ok   bool
	}{
		{"current step", now, cur, true},
		{"previous step", now.Add(-30 * time.Second), cur - 1, true},
		{"next step", now.Add(30 * time.Second), cur + 1, true},
		{"two steps back", now.Add(-60 * time.Second), 0, false},
		{"two steps ahead", now.Add(60 * time.Second), 0, false},
	} {
		code, err := CodeAt(totpTestSecret, c.at)
		if err != nil {
			t.Fatal(err)
		}
		step, ok := MatchTOTP(totpTestSecret, code, now)
		if ok != c.ok || (ok && step != c.want) {
			t.Errorf("%s: MatchTOTP = %d, %v; want %d, %v", c.name, step, ok, c.want, c.ok)
		}
	}
}

func TestMatchTOTPRefusesAWrongCode(t *testing.T) {
	now := time.Now()
	valid, err := CodeAt(totpTestSecret, now)
	if err != nil {
		t.Fatal(err)
	}
	wrong := "000000"
	if valid == wrong {
		wrong = "111111"
	}
	if _, ok := MatchTOTP(totpTestSecret, wrong, now); ok {
		t.Fatal("wrong code accepted")
	}
}

package secretbox

import (
	"encoding/base64"
	"encoding/hex"
	"errors"
	"strings"
	"testing"
)

var testKey = base64.StdEncoding.EncodeToString([]byte("0123456789abcdef0123456789abcdef"))

func TestParseKeyAcceptsHexAndBase64Of32Bytes(t *testing.T) {
	raw := []byte("0123456789abcdef0123456789abcdef")
	for name, in := range map[string]string{
		"hex":       hex.EncodeToString(raw),
		"std":       base64.StdEncoding.EncodeToString(raw),
		"raw std":   base64.RawStdEncoding.EncodeToString(raw),
		"url":       base64.URLEncoding.EncodeToString(raw),
		"padded ws": "  " + hex.EncodeToString(raw) + "\n",
	} {
		got, err := ParseKey(in)
		if err != nil || string(got) != string(raw) {
			t.Errorf("%s: got %q, %v", name, got, err)
		}
	}
}

func TestParseKeyRejectsMalformedKeys(t *testing.T) {
	for name, in := range map[string]string{
		"short":       "abc",
		"31 bytes":    base64.StdEncoding.EncodeToString([]byte("0123456789abcdef0123456789abcde")),
		"33 bytes":    base64.StdEncoding.EncodeToString([]byte("0123456789abcdef0123456789abcdef0")),
		"not encoded": strings.Repeat("!", 44),
		"64 non-hex":  strings.Repeat("z", 64),
	} {
		if _, err := ParseKey(in); err == nil {
			t.Errorf("%s: accepted", name)
		}
	}
	if _, err := New("not a key"); err == nil {
		t.Error("New accepted a malformed key")
	}
}

func TestSealOpenRoundTripAndFormat(t *testing.T) {
	b, err := New(testKey)
	if err != nil || b == nil {
		t.Fatal(err)
	}
	sealed, err := b.Seal("u1", "JBSWY3DPEHPK3PXP")
	if err != nil || !IsEncrypted(sealed) || strings.Contains(sealed, "JBSWY3DPEHPK3PXP") {
		t.Fatalf("sealed = %q, %v", sealed, err)
	}
	again, _ := b.Seal("u1", "JBSWY3DPEHPK3PXP")
	if again == sealed {
		t.Fatal("two seals of one value are identical: the nonce is not random")
	}
	if plain, err := b.Open("u1", sealed); err != nil || plain != "JBSWY3DPEHPK3PXP" {
		t.Fatalf("open = %q, %v", plain, err)
	}
}

func TestOpenRefusesTheWrongKeyTheWrongOwnerAndNoKey(t *testing.T) {
	b, _ := New(testKey)
	sealed, _ := b.Seal("u1", "SECRET")
	other, _ := New(base64.StdEncoding.EncodeToString([]byte("ffffffffffffffffffffffffffffffff")))
	if _, err := other.Open("u1", sealed); !errors.Is(err, ErrWrongKey) {
		t.Errorf("wrong key: %v", err)
	}
	if _, err := b.Open("u2", sealed); !errors.Is(err, ErrWrongKey) {
		t.Errorf("another account's ciphertext opened: %v", err)
	}
	var none *Box
	if _, err := none.Open("u1", sealed); !errors.Is(err, ErrNoKey) {
		t.Errorf("no key: %v", err)
	}
	if _, err := b.Open("u1", Prefix+"!!!"); !errors.Is(err, ErrWrongKey) {
		t.Errorf("garbage: %v", err)
	}
	tampered := sealed[:len(sealed)-2] + "AA"
	if tampered != sealed {
		if _, err := b.Open("u1", tampered); !errors.Is(err, ErrWrongKey) {
			t.Errorf("tampered: %v", err)
		}
	}
}

func TestPlainValuesAndNilBox(t *testing.T) {
	var none *Box
	if got, err := none.Seal("u1", "PLAIN"); err != nil || got != "PLAIN" {
		t.Fatalf("nil box seal: %q, %v", got, err)
	}
	b, _ := New(testKey)
	if got, err := b.Open("u1", "PLAIN"); err != nil || got != "PLAIN" {
		t.Fatalf("plain open: %q, %v", got, err)
	}
	if got, err := b.Seal("u1", ""); err != nil || got != "" {
		t.Fatalf("empty seal: %q, %v", got, err)
	}
	if got, err := New(" "); err != nil || got != nil {
		t.Fatalf("empty key: %v, %v", got, err)
	}
}

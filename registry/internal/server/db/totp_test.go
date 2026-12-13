package db

import "testing"

// Disabling two-factor for an account that no longer exists is a no-op, the
// same as before the row lock, not a server error.
func TestDisableTOTPForMissingUserIsNoop(t *testing.T) {
	d := openAuditDB(t)
	if err := d.DisableTOTP("no-such-user", AuditEntry{IP: "10.0.0.1"}); err != nil {
		t.Fatalf("DisableTOTP for a missing user: %v", err)
	}
	if n := countAudit(t, d); n != 0 {
		t.Fatalf("%d audit rows for a user that was not changed, want 0", n)
	}
}

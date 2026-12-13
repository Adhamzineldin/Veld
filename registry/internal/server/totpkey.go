package server

import (
	"errors"
	"fmt"
	"log"

	"github.com/Adhamzineldin/Veld/registry/internal/server/db"
	"github.com/Adhamzineldin/Veld/registry/internal/server/secretbox"
)

// totpKeySetting names the setting in every message about the key.
const totpKeySetting = `--totp-key, VELD_TOTP_KEY or "totp_key" in registry.config.json`

// protectTOTP applies the TOTP key to the database at start-up. With a key it
// encrypts the plain secrets (one transaction); without one it leaves them
// plain and warns. A stored encrypted secret that the key cannot open stops
// start-up: two-factor is never silently switched off.
func protectTOTP(database *db.DB, box *secretbox.Box) error {
	database.SetTOTPBox(box)
	n, err := database.ProtectTOTPSecrets()
	switch {
	case errors.Is(err, secretbox.ErrNoKey):
		return fmt.Errorf("the database holds encrypted two-factor secrets but no TOTP key is set: set the key they were encrypted with (%s). "+
			"If the key is lost the secrets cannot be recovered: an operator clears them in the users table and each user sets up two-factor again (see the README)", totpKeySetting)
	case errors.Is(err, secretbox.ErrWrongKey):
		return fmt.Errorf("the TOTP key (%s) is not the key the two-factor secrets in the database were encrypted with. "+
			"Set the right key; if it is lost, an operator clears the secrets in the users table and each user sets up two-factor again (see the README)", totpKeySetting)
	case err != nil:
		return fmt.Errorf("protect two-factor secrets: %w", err)
	}
	switch {
	case box == nil:
		log.Printf("WARNING: no TOTP key is set, so two-factor secrets are stored in plain text in the database; set one (%s)", totpKeySetting)
	case n > 0:
		log.Printf("encrypted %d stored two-factor secret(s) with the TOTP key", n)
	}
	return nil
}

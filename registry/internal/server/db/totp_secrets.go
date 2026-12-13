package db

import (
	"database/sql"
	"errors"
	"fmt"

	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
	"github.com/Adhamzineldin/Veld/registry/internal/server/secretbox"
)

// SetTOTPBox sets the box that seals two-factor secrets when they are written
// and opens them when a user is read. A nil box stores them plain. Call
// ProtectTOTPSecrets after it, before serving.
func (d *DB) SetTOTPBox(b *secretbox.Box) { d.totpBox = b }

// openTOTPSecrets replaces the stored secrets of u by their plain values. With
// no box set an encrypted value is left as it is (operator commands read users
// without the key and never use it); the server refuses to start in that case,
// so a request never sees one.
func (d *DB) openTOTPSecrets(u *models.User) error {
	if d.totpBox == nil {
		return nil
	}
	var err error
	if u.TOTPSecret, err = d.totpBox.Open(u.ID, u.TOTPSecret); err != nil {
		return fmt.Errorf("two-factor secret of user %s: %w", u.ID, err)
	}
	if u.PendingTOTPSecret, err = d.totpBox.Open(u.ID, u.PendingTOTPSecret); err != nil {
		return fmt.Errorf("pending two-factor secret of user %s: %w", u.ID, err)
	}
	return nil
}

// ProtectTOTPSecrets checks every stored two-factor secret against the box
// and, with a key, encrypts the plain ones, all in one transaction. It returns
// how many values it encrypted.
//
// An encrypted value that the box cannot open (no key set, or another key)
// stops it with an error that says so: the server must not start and quietly
// treat those accounts as having no second factor. With no key, plain values
// are left plain.
func (d *DB) ProtectTOTPSecrets() (encrypted int, err error) {
	err = d.inTx(func(tx *sql.Tx) error {
		encrypted = 0
		rows, err := tx.Query(`SELECT id, totp_secret, pending_totp_secret FROM users
			WHERE totp_secret <> '' OR pending_totp_secret <> '' ORDER BY id FOR UPDATE`)
		if err != nil {
			return err
		}
		type stored struct{ id, secret, pending string }
		var all []stored
		for rows.Next() {
			var s stored
			if err := rows.Scan(&s.id, &s.secret, &s.pending); err != nil {
				_ = rows.Close()
				return err
			}
			all = append(all, s)
		}
		if err := errors.Join(rows.Err(), rows.Close()); err != nil {
			return err
		}
		for _, s := range all {
			n, err := d.protectOne(tx, s.id, s.secret, s.pending)
			if err != nil {
				return err
			}
			encrypted += n
		}
		return nil
	})
	return encrypted, err
}

// protectOne checks the two values of one account and encrypts the plain ones.
func (d *DB) protectOne(tx *sql.Tx, id, secret, pending string) (int, error) {
	n := 0
	var out [2]string
	for i, v := range []string{secret, pending} {
		plain, err := d.totpBox.Open(id, v) // a value this box cannot open stops start-up
		if err != nil {
			return 0, fmt.Errorf("a stored two-factor secret cannot be read: %w", err)
		}
		out[i] = v
		if d.totpBox != nil && !secretbox.IsEncrypted(v) && v != "" {
			if out[i], err = d.totpBox.Seal(id, plain); err != nil {
				return 0, err
			}
			n++
		}
	}
	if n == 0 {
		return 0, nil
	}
	_, err := tx.Exec(`UPDATE users SET totp_secret=$2, pending_totp_secret=$3 WHERE id=$1`, id, out[0], out[1])
	return n, err
}

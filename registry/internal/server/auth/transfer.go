package auth

import (
	"errors"
)

// Ownership transfer errors, matched with errors.Is.
var (
	ErrTransferForbidden = errors.New("only an owner can transfer ownership")
	ErrTransferNotMember = errors.New("ownership can only go to an existing member")
	ErrTransferSelf      = errors.New("you already own this organization")
)

// CheckTransfer decides whether an actor may hand the organization's
// ownership to a target. actor and target are their roles now (RoleNone for
// a non-member); self is true when they are the same user. The transfer
// makes the target owner and the actor admin, in that order, so the org
// always keeps an owner: the last-owner rule holds without a separate check.
func CheckTransfer(actor, target Role, self bool) error {
	if actor != RoleOwner {
		return ErrTransferForbidden
	}
	if self {
		return ErrTransferSelf
	}
	if target == RoleNone {
		return ErrTransferNotMember
	}
	return nil
}

package auth

import (
	"errors"
	"fmt"
)

// Role is a user's role in an organization.
type Role string

const (
	RoleNone   Role = "" // not a member
	RoleMember Role = "member"
	RoleAdmin  Role = "admin"
	RoleOwner  Role = "owner"
)

// roleRank orders roles; a higher rank includes every lower one.
var roleRank = map[Role]int{RoleNone: 0, RoleMember: 1, RoleAdmin: 2, RoleOwner: 3}

// ErrUnknownRole means a role name does not exist.
var ErrUnknownRole = errors.New("role must be owner, admin or member")

// ParseRole validates a role name from a request. An empty name means member.
func ParseRole(name string) (Role, error) {
	if name == "" {
		return RoleMember, nil
	}
	r := Role(name)
	if roleRank[r] == 0 {
		return RoleNone, fmt.Errorf("%w: %q", ErrUnknownRole, name)
	}
	return r, nil
}

// AtLeast reports whether r includes min.
func (r Role) AtLeast(min Role) bool { return roleRank[r] >= roleRank[min] }

// Membership errors, matched with errors.Is.
var (
	ErrMembershipForbidden = errors.New("not allowed to make this membership change")
	ErrLastOwner           = errors.New("an organization must keep at least one owner")
)

// MembershipChange is one proposed change to an organization's members.
type MembershipChange struct {
	Actor   Role // role of the caller
	Current Role // target's role now; RoleNone if not a member
	Next    Role // target's role afterwards; RoleNone to remove
	Owners  int  // number of owners before the change
}

// CheckManager is the first membership rule: only owners and admins manage
// members. It is checked before the target of a change is looked at.
func CheckManager(actor Role) error {
	if !actor.AtLeast(RoleAdmin) {
		return fmt.Errorf("%w: owners and admins manage members", ErrMembershipForbidden)
	}
	return nil
}

// Check applies the membership rules (review ch.13 §13.2, F-REG-04):
//   - only owners and admins manage members;
//   - only owners may grant, change or remove the owner role;
//   - the last owner can never be demoted or removed.
func (c MembershipChange) Check() error {
	if err := CheckManager(c.Actor); err != nil {
		return err
	}
	touchesOwner := c.Current == RoleOwner || c.Next == RoleOwner
	if touchesOwner && c.Actor != RoleOwner {
		return fmt.Errorf("%w: only owners can grant, change or remove the owner role", ErrMembershipForbidden)
	}
	if c.Current == RoleOwner && c.Next != RoleOwner && c.Owners <= 1 {
		return ErrLastOwner
	}
	return nil
}

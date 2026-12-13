package auth

import (
	"errors"
	"testing"
)

func TestCheckTransfer(t *testing.T) {
	cases := []struct {
		name          string
		actor, target Role
		self          bool
		want          error
	}{
		{"owner hands over to an admin", RoleOwner, RoleAdmin, false, nil},
		{"owner hands over to a member", RoleOwner, RoleMember, false, nil},
		{"owner hands over to another owner", RoleOwner, RoleOwner, false, nil},
		{"admin cannot transfer", RoleAdmin, RoleMember, false, ErrTransferForbidden},
		{"member cannot transfer", RoleMember, RoleAdmin, false, ErrTransferForbidden},
		{"outsider cannot transfer", RoleNone, RoleMember, false, ErrTransferForbidden},
		{"owner cannot transfer to a non-member", RoleOwner, RoleNone, false, ErrTransferNotMember},
		{"owner cannot transfer to self", RoleOwner, RoleOwner, true, ErrTransferSelf},
		{"non-owner to self is refused as forbidden", RoleAdmin, RoleAdmin, true, ErrTransferForbidden},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			err := CheckTransfer(tc.actor, tc.target, tc.self)
			if tc.want == nil {
				if err != nil {
					t.Fatalf("err = %v, want nil", err)
				}
				return
			}
			if !errors.Is(err, tc.want) {
				t.Fatalf("err = %v, want %v", err, tc.want)
			}
		})
	}
}

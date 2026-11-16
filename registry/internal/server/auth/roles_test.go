package auth

import (
	"errors"
	"testing"
)

func TestMembershipChangeCheck(t *testing.T) {
	cases := []struct {
		name   string
		change MembershipChange
		want   error
	}{
		{"owner adds member", MembershipChange{RoleOwner, RoleNone, RoleMember, 1}, nil},
		{"admin adds member", MembershipChange{RoleAdmin, RoleNone, RoleMember, 1}, nil},
		{"admin promotes member to admin", MembershipChange{RoleAdmin, RoleMember, RoleAdmin, 1}, nil},
		{"admin removes member", MembershipChange{RoleAdmin, RoleMember, RoleNone, 1}, nil},
		{"member adds member", MembershipChange{RoleMember, RoleNone, RoleMember, 1}, ErrMembershipForbidden},
		{"outsider adds member", MembershipChange{RoleNone, RoleNone, RoleMember, 1}, ErrMembershipForbidden},
		{"admin grants owner", MembershipChange{RoleAdmin, RoleMember, RoleOwner, 1}, ErrMembershipForbidden},
		{"admin demotes owner (F-REG-04)", MembershipChange{RoleAdmin, RoleOwner, RoleMember, 2}, ErrMembershipForbidden},
		{"admin removes owner (F-REG-04)", MembershipChange{RoleAdmin, RoleOwner, RoleNone, 2}, ErrMembershipForbidden},
		{"owner grants owner", MembershipChange{RoleOwner, RoleMember, RoleOwner, 1}, nil},
		{"owner demotes one of two owners", MembershipChange{RoleOwner, RoleOwner, RoleAdmin, 2}, nil},
		{"owner demotes the last owner", MembershipChange{RoleOwner, RoleOwner, RoleAdmin, 1}, ErrLastOwner},
		{"owner removes the last owner", MembershipChange{RoleOwner, RoleOwner, RoleNone, 1}, ErrLastOwner},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			err := tc.change.Check()
			if tc.want == nil && err != nil {
				t.Fatalf("Check = %v, want nil", err)
			}
			if tc.want != nil && !errors.Is(err, tc.want) {
				t.Fatalf("Check = %v, want %v", err, tc.want)
			}
		})
	}
}

func TestParseRole(t *testing.T) {
	if r, err := ParseRole(""); err != nil || r != RoleMember {
		t.Fatalf(`ParseRole("") = %q, %v; want member`, r, err)
	}
	for _, name := range []string{"owner", "admin", "member"} {
		if r, err := ParseRole(name); err != nil || string(r) != name {
			t.Fatalf("ParseRole(%q) = %q, %v", name, r, err)
		}
	}
	if _, err := ParseRole("root"); !errors.Is(err, ErrUnknownRole) {
		t.Fatalf("ParseRole(root) = %v, want %v", err, ErrUnknownRole)
	}
}

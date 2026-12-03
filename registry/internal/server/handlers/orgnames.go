package handlers

import (
	"errors"
	"fmt"
)

// Limits for the free-text fields of an organization.
const (
	maxOrgDisplayName = 100
	maxOrgDescription = 2000
)

// reservedOrgNames cannot be registered: they would look official or clash
// with paths of the registry itself.
var reservedOrgNames = map[string]bool{
	"admin": true, "administrator": true, "api": true, "app": true, "auth": true,
	"help": true, "login": true, "logout": true, "official": true, "org": true,
	"orgs": true, "package": true, "packages": true, "registry": true, "root": true,
	"security": true, "settings": true, "signup": true, "static": true, "support": true,
	"system": true, "veld": true, "www": true,
}

// validateNewOrg checks a new organization. Its name follows the same rule as
// the org part of a published package (orgNameRe), so every org that can be
// created can also publish.
func validateNewOrg(b createOrgBody) error {
	if !orgNameRe.MatchString(b.Name) {
		return errors.New("org name must be 1 to 64 characters: lowercase letters, digits and '-', starting with a letter or digit")
	}
	if reservedOrgNames[b.Name] {
		return fmt.Errorf("org name %q is reserved", b.Name)
	}
	if len(b.DisplayName) > maxOrgDisplayName {
		return fmt.Errorf("display_name is longer than %d bytes", maxOrgDisplayName)
	}
	if len(b.Description) > maxOrgDescription {
		return fmt.Errorf("description is longer than %d bytes", maxOrgDescription)
	}
	return nil
}

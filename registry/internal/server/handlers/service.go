package handlers

import "github.com/Adhamzineldin/Veld/registry/internal/server/models"

// kindOf is the kind a validated manifest declares: a service when it has a
// [service] table, unknown otherwise.
func kindOf(m *PackageManifest) string {
	if m.Service == nil {
		return models.KindUnknown
	}
	return models.KindService
}

// consumesOf is the list of services a validated manifest consumes.
func consumesOf(m *PackageManifest) []string {
	if m.Service == nil {
		return nil
	}
	return append([]string(nil), m.Service.Consumes...)
}

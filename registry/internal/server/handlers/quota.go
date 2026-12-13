package handlers

import (
	"errors"
	"net/http"

	"github.com/Adhamzineldin/Veld/registry/internal/server/db"
)

// checkQuota returns a *db.QuotaError when a version of size bytes would take
// orgID past the storage quota. It is a fast refusal; the insert repeats the
// check under a lock, and that check decides.
func (h *PackageHandler) checkQuota(orgID string, size int64) error {
	if h.OrgQuotaBytes <= 0 {
		return nil
	}
	used, err := h.DB.OrgStorageUsed(orgID)
	if err != nil {
		return err
	}
	if used+size > h.OrgQuotaBytes {
		return &db.QuotaError{Used: used, Limit: h.OrgQuotaBytes, Needed: size}
	}
	return nil
}

// writeQuotaError answers a quota refusal with 403, with the used and limit
// bytes in the message, and any other failure with 500.
func writeQuotaError(w http.ResponseWriter, err error) {
	var quota *db.QuotaError
	if errors.As(err, &quota) {
		jsonError(w, quota.Error(), http.StatusForbidden)
		return
	}
	jsonError(w, "server error", http.StatusInternalServerError)
}

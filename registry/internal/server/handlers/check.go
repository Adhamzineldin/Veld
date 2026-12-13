package handlers

import (
	"encoding/json"
	"fmt"
	"net/http"
	"strings"

	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

// Limits on the signatures a publish may send.
const (
	maxSignatures        = 10000
	maxSignatureOpLength = 256
	maxSignatureLength   = 512
)

// versionCheck is the publish tool's breaking-change check (veld diff) of a
// service, sent in the publish form's "check" field as JSON.
type versionCheck struct {
	Breaking   bool              `json:"breaking"`
	Signatures map[string]string `json:"signatures"`
}

// checkOutcome is what the registry records and reports for one publish.
type checkOutcome struct {
	status     string
	breaking   bool
	previous   string
	signatures map[string]string
	warning    string
	suggestion *deprecationSuggestion
}

// readCheck parses the optional "check" form field. An empty field means no
// check was sent.
func readCheck(raw string) (*versionCheck, error) {
	if raw == "" {
		return nil, nil
	}
	var c versionCheck
	if err := json.Unmarshal([]byte(raw), &c); err != nil {
		return nil, fmt.Errorf("check must be JSON {\"breaking\": bool, \"signatures\": {...}}")
	}
	if err := validateSignatures(c.Signatures); err != nil {
		return nil, err
	}
	return &c, nil
}

func validateSignatures(sigs map[string]string) error {
	if len(sigs) > maxSignatures {
		return fmt.Errorf("check lists more than %d signatures", maxSignatures)
	}
	for op, sig := range sigs {
		if strings.TrimSpace(op) == "" || len(op) > maxSignatureOpLength {
			return fmt.Errorf("a signature name must be 1 to %d characters", maxSignatureOpLength)
		}
		if len(sig) > maxSignatureLength {
			return fmt.Errorf("signature of %q is longer than %d characters", op, maxSignatureLength)
		}
	}
	return nil
}

// evaluateCheck decides the check status of publishing version. Only a
// service is checked: for any other package, or when no check was sent, the
// status is not_checked. The registry never computes a signature or a diff;
// it only compares the reported breaking change with the version numbers.
func evaluateCheck(kind string, check *versionCheck, version string, live []*models.PackageVersion) checkOutcome {
	if kind != models.KindService || check == nil {
		return checkOutcome{status: models.CheckNotChecked}
	}
	out := checkOutcome{status: models.CheckPassed, breaking: check.Breaking, signatures: check.Signatures}
	prev := previousVersion(version, live)
	if prev != nil {
		out.previous = prev.Version
	}
	if !check.Breaking {
		return out
	}
	out.status = models.CheckBreaking
	if prev != nil && majorOf(version) <= majorOf(prev.Version) {
		out.status = models.CheckBumpRequired
		out.warning = fmt.Sprintf("breaking change since %s: publish a new major version, not %s",
			prev.Version, version)
	}
	return out
}

// previousVersion is the highest live version below version, or nil.
func previousVersion(version string, live []*models.PackageVersion) *models.PackageVersion {
	var prev *models.PackageVersion
	for _, v := range live {
		if models.CompareSemver(v.Version, version) >= 0 {
			continue
		}
		if prev == nil || models.CompareSemver(v.Version, prev.Version) > 0 {
			prev = v
		}
	}
	return prev
}

func majorOf(version string) int {
	major, _, _, _ := models.ParseSemver(version)
	return major
}

// applyTo copies the outcome onto the version row about to be stored.
func (o checkOutcome) applyTo(v *models.PackageVersion) {
	v.CheckStatus = o.status
	v.CheckBreaking = o.breaking
	v.CheckPrevious = o.previous
	v.Signatures = o.signatures
}

// checkPublish reads the publish's check, evaluates it against the package's
// live versions, and refuses a bump_required outcome when enforcement is on.
// It answers the error itself and returns ok=false when the publish must stop.
func (h *PackageHandler) checkPublish(w http.ResponseWriter, r *http.Request, pkg *models.Package, m *PackageManifest, version string) (checkOutcome, bool) {
	check, err := readCheck(r.FormValue("check"))
	if err != nil {
		jsonError(w, err.Error(), http.StatusBadRequest)
		return checkOutcome{}, false
	}
	live, err := h.DB.ListPackageVersions(pkg.ID)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return checkOutcome{}, false
	}
	out := evaluateCheck(kindOf(m), check, version, live)
	out.suggestion = suggestDeprecation(pkg, version, live)
	if out.status == models.CheckBumpRequired && h.EnforceVersionCheck {
		jsonError(w, out.warning, http.StatusUnprocessableEntity)
		return out, false
	}
	return out, true
}

// publishResponse is the body of a successful publish. It keeps the fields the
// clients read (package, version, size, sha256) and adds the check's verdict,
// with its warning when there is one.
func publishResponse(orgName, pkgName string, pv *models.PackageVersion, size int64, sha string, outcome checkOutcome) map[string]interface{} {
	resp := map[string]interface{}{
		"package":      fmt.Sprintf("@%s/%s", orgName, pkgName),
		"version":      pv.Version,
		"size":         size,
		"sha256":       sha,
		"check_status": outcome.status,
	}
	if outcome.suggestion != nil {
		resp["suggestion"] = outcome.suggestion
	}
	if outcome.warning != "" {
		resp["warnings"] = []string{outcome.warning}
	}
	return resp
}

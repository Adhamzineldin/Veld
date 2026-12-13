package handlers

import (
	"fmt"
	"net/http"

	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

// Limits on the signatures a manifest may list.
const (
	maxSignatures        = 10000
	maxSignatureOpLength = 256
	maxSignatureLength   = 512
)

// versionCheck is what a manifest says about a service's breaking changes:
// whether it has a [check] table, the verdict in it, and the [signatures]
// table. The signatures are kept even without a check: they are the baseline
// the next check is made against.
type versionCheck struct {
	Present    bool
	Breaking   bool
	Signatures map[string]string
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

// checkOf reads the check of a validated manifest.
func checkOf(m *PackageManifest) *versionCheck {
	c := &versionCheck{Signatures: m.Signatures}
	if m.Check != nil {
		c.Present = true
		c.Breaking = m.Check.Breaking
	}
	return c
}

// validateSignatures checks the size of a manifest's [signatures] table. The
// registry stores the signatures verbatim; it never computes them.
func validateSignatures(sigs map[string]string) error {
	if len(sigs) > maxSignatures {
		return fmt.Errorf("[signatures] lists more than %d operations", maxSignatures)
	}
	for op, sig := range sigs {
		if op == "" || len(op) > maxSignatureOpLength {
			return fmt.Errorf("a [signatures] name must be 1 to %d characters", maxSignatureOpLength)
		}
		if len(sig) > maxSignatureLength {
			return fmt.Errorf("signature of %q is longer than %d characters", op, maxSignatureLength)
		}
	}
	return nil
}

// evaluateCheck decides the outcome of publishing version. Only a service is
// checked: for any other package the outcome is not_checked and nothing is
// kept. For a service the signatures are always kept, and the status is
// not_checked unless the manifest has a [check] table. The registry never
// computes a signature or a diff; it compares the reported breaking change
// with the version numbers.
func evaluateCheck(kind string, check *versionCheck, version string, live []*models.PackageVersion) checkOutcome {
	if kind != models.KindService {
		return checkOutcome{status: models.CheckNotChecked}
	}
	out := checkOutcome{status: models.CheckNotChecked, signatures: check.Signatures}
	prev := previousVersion(version, live)
	if prev != nil {
		out.previous = prev.Version
	}
	if !check.Present {
		return out
	}
	out.status = models.CheckPassed
	out.breaking = check.Breaking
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

// checkPublish evaluates the manifest's check against the package's live
// versions, adds the major-version suggestion, and refuses a bump_required
// outcome when enforcement is on. It answers the error itself and returns
// ok=false when the publish must stop.
func (h *PackageHandler) checkPublish(w http.ResponseWriter, pkg *models.Package, m *PackageManifest, version string) (checkOutcome, bool) {
	live, err := h.DB.ListPackageVersions(pkg.ID)
	if err != nil {
		jsonError(w, "server error", http.StatusInternalServerError)
		return checkOutcome{}, false
	}
	out := evaluateCheck(kindOf(m), checkOf(m), version, live)
	out.suggestion = suggestDeprecation(pkg, version, live)
	if out.status == models.CheckBumpRequired && h.EnforceVersionCheck {
		jsonError(w, out.warning, http.StatusUnprocessableEntity)
		return out, false
	}
	return out, true
}

// publishResponse is the body of a successful publish. It keeps the fields the
// clients read (package, version, size, sha256) and adds the check's verdict,
// its warning, and the major-version suggestion when there are any.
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

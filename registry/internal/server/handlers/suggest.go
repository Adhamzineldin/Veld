package handlers

import (
	"fmt"

	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

// deprecationSuggestion is offered when a publish starts a new major version:
// it names the one request that deprecates the older majors. Nothing is
// deprecated automatically; the owner decides whether to send it.
type deprecationSuggestion struct {
	Message string `json:"message"`
	Command string `json:"command"`
}

// suggestDeprecation returns the suggestion for publishing version of pkg, or
// nil. A pre-release never starts a major, and a pre-release already published
// does not count as one: the suggestion is for a final version that is above
// every final major published so far, and only when some final version exists.
func suggestDeprecation(pkg *models.Package, version string, live []*models.PackageVersion) *deprecationSuggestion {
	if !isFinal(version) {
		return nil
	}
	major := majorOf(version)
	hasFinal := false
	for _, v := range live {
		if !isFinal(v.Version) {
			continue
		}
		if majorOf(v.Version) >= major {
			return nil
		}
		hasFinal = true
	}
	if !hasFinal {
		return nil
	}
	name := fmt.Sprintf("@%s/%s", pkg.OrgName, pkg.Name)
	return &deprecationSuggestion{
		Message: fmt.Sprintf("%s %s starts a new major version: deprecate the older majors", name, version),
		Command: fmt.Sprintf(
			`curl -X POST -H "Authorization: Bearer $VELD_TOKEN" -H "Content-Type: application/json" `+
				`--data '{"range":"<%d.0.0","message":"superseded by %s"}' `+
				`$VELD_REGISTRY/api/v1/packages/%s/%s/deprecate`,
			major, version, pkg.OrgName, pkg.Name),
	}
}

// isFinal reports whether version is a release, not a pre-release.
func isFinal(version string) bool {
	_, _, _, pre := models.ParseSemver(version)
	return pre == ""
}

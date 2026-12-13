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
// nil when version does not start a new major (a live version with an equal
// or higher major already exists, or the package has no live versions).
func suggestDeprecation(pkg *models.Package, version string, live []*models.PackageVersion) *deprecationSuggestion {
	if len(live) == 0 {
		return nil
	}
	major := majorOf(version)
	for _, v := range live {
		if majorOf(v.Version) >= major {
			return nil
		}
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

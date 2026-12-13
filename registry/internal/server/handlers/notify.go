package handlers

import (
	"fmt"
	"log"
	"sort"
	"strings"
	"time"

	"github.com/Adhamzineldin/Veld/registry/internal/server/db"
	"github.com/Adhamzineldin/Veld/registry/internal/server/email"
	"github.com/Adhamzineldin/Veld/registry/internal/server/models"
)

// maxListedDependents bounds how many affected packages one e-mail names.
const maxListedDependents = 20

// notice is what one person is to be told about one deprecation: the
// deprecated versions that matter to them, and the packages of theirs that
// depend on those versions.
type notice struct {
	to         db.Contact
	versions   map[string]bool
	dependents map[string]bool
}

// notifyDeprecation e-mails the owners of every organization, other than the
// deprecating one, that has a live package version depending on one of the
// deprecated versions. Each person gets one e-mail per deprecation (the
// same versions and message are never mailed twice, see
// db.ClaimDeprecationNotice) however many of their organizations are affected.
// It sends nothing when e-mail is not configured, and it never fails the
// deprecation: problems are logged. It returns at once; mail goes out in the
// background.
func (h *PackageHandler) notifyDeprecation(pkg *models.Package, versions []string, message string, sunset *time.Time) {
	if !h.Email.Enabled() || len(versions) == 0 || message == "" {
		return
	}
	notices, err := h.deprecationNotices(pkg, versions)
	if err != nil {
		log.Printf("deprecation notice for @%s/%s: %v", pkg.OrgName, pkg.Name, err)
		return
	}
	pkgName := fmt.Sprintf("@%s/%s", pkg.OrgName, pkg.Name)
	for _, n := range notices {
		go h.sendDeprecationNotice(n, pkg.ID, pkgName, message, sunset)
	}
}

// deprecationNotices works out who is to be told what, in a stable order.
func (h *PackageHandler) deprecationNotices(pkg *models.Package, versions []string) ([]*notice, error) {
	dependents, err := h.DB.ListDependents(fmt.Sprintf("@%s/%s", pkg.OrgName, pkg.Name))
	if err != nil {
		return nil, err
	}
	byUser := map[string]*notice{}
	owners := map[string][]db.Contact{}
	for _, dep := range dependents {
		if dep.OrgID == pkg.OrgID {
			continue
		}
		hit := versionsHit(dep.Range, versions)
		if len(hit) == 0 {
			continue
		}
		if _, ok := owners[dep.OrgID]; !ok {
			if owners[dep.OrgID], err = h.DB.OrgOwnerContacts(dep.OrgID); err != nil {
				return nil, err
			}
		}
		for _, c := range owners[dep.OrgID] {
			n := byUser[c.UserID]
			if n == nil {
				n = &notice{to: c, versions: map[string]bool{}, dependents: map[string]bool{}}
				byUser[c.UserID] = n
			}
			for _, v := range hit {
				n.versions[v] = true
			}
			n.dependents[fmt.Sprintf("@%s/%s@%s", dep.OrgName, dep.Name, dep.Version)] = true
		}
	}
	out := make([]*notice, 0, len(byUser))
	for _, n := range byUser {
		out = append(out, n)
	}
	sort.Slice(out, func(i, j int) bool { return out[i].to.UserID < out[j].to.UserID })
	return out, nil
}

// versionsHit returns the deprecated versions a dependency range accepts. A
// range the registry cannot read counts as accepting all of them: telling
// someone too much beats telling them nothing.
func versionsHit(rangeText string, versions []string) []string {
	rng, err := models.ParseRange(rangeText)
	if err != nil {
		return versions
	}
	var hit []string
	for _, v := range versions {
		if rng.Matches(v) {
			hit = append(hit, v)
		}
	}
	return hit
}

// sendDeprecationNotice claims each version for the person, mails the ones that
// were not claimed before, and gives the claims back if the mail fails.
func (h *PackageHandler) sendDeprecationNotice(n *notice, pkgID, pkgName, message string, sunset *time.Time) {
	var fresh []string
	for v := range n.versions {
		ok, err := h.DB.ClaimDeprecationNotice(n.to.UserID, pkgID, v, message)
		if err != nil {
			log.Printf("deprecation notice for %s: claim: %v", pkgName, err)
			continue
		}
		if ok {
			fresh = append(fresh, v)
		}
	}
	if len(fresh) == 0 {
		return
	}
	sort.Slice(fresh, func(i, j int) bool { return models.CompareSemver(fresh[i], fresh[j]) < 0 })
	deps, more := listedDependents(n.dependents)
	sunsetText := ""
	if sunset != nil {
		sunsetText = sunset.UTC().Format(time.RFC3339)
	}
	subject := fmt.Sprintf("Veld Registry: %s %s deprecated", pkgName, strings.Join(fresh, ", "))
	body := email.DeprecationEmail(n.to.Username, pkgName, fresh, message, sunsetText, deps, more)
	if err := email.Send(h.Email, n.to.Email, subject, body); err != nil {
		log.Printf("[email] ERROR sending deprecation notice of %s to user %s: %v", pkgName, n.to.UserID, err)
		for _, v := range fresh {
			if rerr := h.DB.ReleaseDeprecationNotice(n.to.UserID, pkgID, v, message); rerr != nil {
				log.Printf("deprecation notice for %s: release: %v", pkgName, rerr)
			}
		}
	}
}

// listedDependents sorts the affected packages and cuts the list at the limit.
func listedDependents(set map[string]bool) ([]string, int) {
	all := make([]string, 0, len(set))
	for d := range set {
		all = append(all, d)
	}
	sort.Strings(all)
	if len(all) > maxListedDependents {
		return all[:maxListedDependents], len(all) - maxListedDependents
	}
	return all, 0
}

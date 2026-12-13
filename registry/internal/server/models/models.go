// Package models defines all shared data structures for the Veld Registry server.
package models

import (
	"encoding/json"
	"time"
)

// User represents a registry account.
type User struct {
	ID                string    `json:"id"`
	Email             string    `json:"email"`
	Username          string    `json:"username"`
	PasswordHash      string    `json:"-"`
	EmailVerified     bool      `json:"email_verified"`
	TOTPEnabled       bool      `json:"totp_enabled"`
	TOTPSecret        string    `json:"-"`
	PendingTOTPSecret string    `json:"-"`
	CreatedAt         time.Time `json:"created_at"`
}

// Org represents a registry organisation (the @acme scope).
type Org struct {
	ID          string    `json:"id"`
	Name        string    `json:"name"`
	DisplayName string    `json:"display_name"`
	Description string    `json:"description"`
	CreatedAt   time.Time `json:"created_at"`
	// DefaultVisibility is the visibility a new package takes: public or private.
	DefaultVisibility string `json:"default_visibility"`
}

// OrgMember links a user to an org with a role.
type OrgMember struct {
	OrgID    string `json:"org_id"`
	UserID   string `json:"user_id"`
	Username string `json:"username,omitempty"`
	Email    string `json:"email,omitempty"`
	Role     string `json:"role"` // owner | admin | member
}

// Package is a published veld contract package.
type Package struct {
	ID            string    `json:"id"`
	OrgID         string    `json:"org_id"`
	OrgName       string    `json:"org_name,omitempty"`
	Name          string    `json:"name"`
	Description   string    `json:"description"`
	Visibility    string    `json:"visibility"` // public | private
	CreatedBy     string    `json:"created_by"`
	CreatedAt     time.Time `json:"created_at"`
	LatestVersion string    `json:"latest_version,omitempty"`
	VersionCount  int       `json:"version_count,omitempty"`
}

// PackageVersion is a specific semver release of a package.
type PackageVersion struct {
	ID          string `json:"id"`
	PackageID   string `json:"package_id"`
	PackageName string `json:"package_name,omitempty"`
	OrgName     string `json:"org_name,omitempty"`
	Version     string `json:"version"`
	TarballKey  string `json:"tarball_key"`
	TarballSHA  string `json:"tarball_sha256"`
	TarballSize int64  `json:"tarball_size"`
	Manifest    string `json:"manifest"` // raw JSON of veld.config.json
	Deprecated  string `json:"deprecated,omitempty"`
	// DeletedAt is set when the version was deleted. The row stays as a
	// tombstone so the version number can never be published again.
	DeletedAt *time.Time `json:"deleted_at,omitempty"`
	// Yanked is true while the version is yanked: it stays downloadable by
	// its exact number but is hidden from new resolution. Present reports a
	// yanked version with no deprecation message as deprecated.
	Yanked     bool       `json:"yanked"`
	YankedAt   *time.Time `json:"yanked_at,omitempty"`
	YankReason string     `json:"yank_reason,omitempty"`
	// SunsetAt is the date after which a deprecated version is past its sunset.
	// SunsetPassed is computed when the version is presented; it is advice only.
	SunsetAt     *time.Time `json:"sunset_at,omitempty"`
	SunsetPassed bool       `json:"sunset_passed"`
	// Kind is KindService when the package's manifest has a [service] table,
	// and KindUnknown otherwise. Consumes lists the services a service calls.
	Kind     string   `json:"kind"`
	Consumes []string `json:"consumes,omitempty"`
	// CheckStatus is the registry's verdict on the version's breaking-change
	// check: not_checked, passed, breaking (a breaking change with a major
	// bump), or bump_required (a breaking change without one). CheckPrevious is
	// the version the check compared against. Signatures are the per-operation
	// signatures the publish tool sent; the registry stores them verbatim.
	CheckStatus   string            `json:"check_status"`
	CheckBreaking bool              `json:"check_breaking"`
	CheckPrevious string            `json:"check_previous,omitempty"`
	Signatures    map[string]string `json:"signatures,omitempty"`
	// Dependencies is the package's own `[dependencies]` (name -> semver range), derived
	// from Manifest so clients can resolve a graph without downloading.
	Dependencies map[string]string `json:"dependencies"`
	PublishedBy  string            `json:"published_by,omitempty"`
	PublishedAt  time.Time         `json:"published_at"`
}

// Token is an API authentication token.
type Token struct {
	ID     string `json:"id"`
	UserID string `json:"user_id"`
	OrgID  string `json:"org_id,omitempty"`
	// ParentID is the API token that created this one ("" = created by a
	// session). The database deletes a token together with its parent.
	ParentID  string     `json:"parent_token_id,omitempty"`
	Name      string     `json:"name"`
	TokenHash string     `json:"-"`
	Scopes    []string   `json:"scopes"`
	ExpiresAt *time.Time `json:"expires_at,omitempty"`
	LastUsed  *time.Time `json:"last_used,omitempty"`
	CreatedAt time.Time  `json:"created_at"`
	// Plain token — only populated on creation, never stored.
	PlainToken string `json:"token,omitempty"`
}

// PublishRequest is parsed from a multipart publish upload.
type PublishRequest struct {
	OrgName  string `json:"org"`
	PkgName  string `json:"name"`
	Version  string `json:"version"`
	Manifest string `json:"manifest"`
	// Dependencies is taken from the validated tarball manifest, never from the client.
	Dependencies map[string]string `json:"dependencies,omitempty"`
}

// FillDependencies sets Dependencies from the stored Manifest JSON (empty when absent).
func (v *PackageVersion) FillDependencies() {
	v.Dependencies = map[string]string{}
	var m struct {
		Dependencies map[string]string `json:"dependencies"`
	}
	if json.Unmarshal([]byte(v.Manifest), &m) == nil {
		for k, r := range m.Dependencies {
			v.Dependencies[k] = r
		}
	}
}

// Present fills the fields a client reads from a stored row: the dependency
// map, and the yank state. A yanked version with no deprecation message reads
// as deprecated ("yanked: <reason>"), so every resolver that skips deprecated
// versions also skips it. The stored deprecation message is never changed.
func (v *PackageVersion) Present(now time.Time) {
	v.FillDependencies()
	v.Yanked = v.YankedAt != nil
	// A sunset only means something on a version that is deprecated as stored.
	deprecated := v.Deprecated != ""
	v.SunsetPassed = deprecated && v.SunsetAt != nil && now.After(*v.SunsetAt)
	if v.Yanked && !deprecated {
		v.Deprecated = "yanked: " + v.YankReason
	}
}

// Semver helpers ─────────────────────────────────────────────────────────────

// ParseSemver returns (major, minor, patch, pre-release) from "1.2.3" or "1.2.3-beta".
func ParseSemver(v string) (int, int, int, string) {
	// Strip leading 'v'
	if len(v) > 0 && v[0] == 'v' {
		v = v[1:]
	}
	var major, minor, patch int
	var pre string
	// Split off pre-release
	for i, c := range v {
		if c == '-' {
			pre = v[i+1:]
			v = v[:i]
			break
		}
	}
	parts := splitDots(v)
	if len(parts) >= 1 {
		major = atoi(parts[0])
	}
	if len(parts) >= 2 {
		minor = atoi(parts[1])
	}
	if len(parts) >= 3 {
		patch = atoi(parts[2])
	}
	return major, minor, patch, pre
}

// CompareSemver returns -1, 0, or +1.
func CompareSemver(a, b string) int {
	ma, na, pa, prea := ParseSemver(a)
	mb, nb, pb, preb := ParseSemver(b)
	if ma != mb {
		return cmp(ma, mb)
	}
	if na != nb {
		return cmp(na, nb)
	}
	if pa != pb {
		return cmp(pa, pb)
	}
	// pre-release < release
	if prea == "" && preb != "" {
		return 1
	}
	if prea != "" && preb == "" {
		return -1
	}
	if prea < preb {
		return -1
	}
	if prea > preb {
		return 1
	}
	return 0
}

func cmp(a, b int) int {
	if a < b {
		return -1
	}
	return 1
}

func splitDots(s string) []string {
	var out []string
	cur := ""
	for _, c := range s {
		if c == '.' {
			out = append(out, cur)
			cur = ""
		} else {
			cur += string(c)
		}
	}
	out = append(out, cur)
	return out
}

func atoi(s string) int {
	n := 0
	for _, c := range s {
		if c < '0' || c > '9' {
			break
		}
		n = n*10 + int(c-'0')
	}
	return n
}

// AuditEvent is one recorded action, as listed on an organization's audit page.
type AuditEvent struct {
	ID        int64           `json:"id"`
	CreatedAt time.Time       `json:"created_at"`
	ActorID   string          `json:"actor_id"`
	Actor     string          `json:"actor"` // username; "" when the account no longer exists
	Action    string          `json:"action"`
	Target    string          `json:"target"`
	IP        string          `json:"ip"`
	Detail    json.RawMessage `json:"detail"`
}

// Kinds of package, as recorded for each version.
const (
	KindUnknown = "unknown" // no [service] table in the manifest
	KindService = "service"
)

// Check states of a version (PackageVersion.CheckStatus).
const (
	CheckNotChecked   = "not_checked"   // no check was sent, or the package is not a service
	CheckPassed       = "passed"        // the check found no breaking change
	CheckBreaking     = "breaking"      // a breaking change, with a major version bump
	CheckBumpRequired = "bump_required" // a breaking change without a major version bump
)

// Invitation is a pending offer to join an organization. It never carries an
// e-mail address: the invitee is not a member yet.
type Invitation struct {
	ID             string    `json:"id"`
	Org            string    `json:"org"`
	OrgDisplayName string    `json:"org_display_name,omitempty"`
	Invitee        string    `json:"invitee"`
	Role           string    `json:"role"`
	InvitedBy      string    `json:"invited_by"`
	CreatedAt      time.Time `json:"created_at"`
	ExpiresAt      time.Time `json:"expires_at"`
}

package models

// LatestStable returns the highest version a new install should pick: live,
// not yanked, not deprecated, and not a pre-release. It is nil when there is none.
// The versions must already be presented (see PackageVersion.Present).
func LatestStable(versions []*PackageVersion) *PackageVersion {
	var best *PackageVersion
	for _, v := range versions {
		if v.DeletedAt != nil || v.Yanked || v.Deprecated != "" {
			continue
		}
		if _, _, _, pre := ParseSemver(v.Version); pre != "" {
			continue
		}
		if best == nil || CompareSemver(v.Version, best.Version) > 0 {
			best = v
		}
	}
	return best
}

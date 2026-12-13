package handlers

import (
	"archive/tar"
	"compress/gzip"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"path"
	"regexp"
	"strings"

	"github.com/BurntSushi/toml"
)

// Package limits that are not configurable. The registry never extracts a
// package to disk; it only streams through it. The size and file-count
// limits come from the configuration (see Limits).
const (
	maxManifestBytes   = 256 << 10
	manifestFileName   = "veld-package.toml"
	supportedLanguage  = "2"
	maxDescriptionSize = 2000
	maxDependencies    = 256
	maxRangeLength     = 128
	maxEntryNameBytes  = 4096 // longest entry path (PATH_MAX on Linux)
)

var (
	orgNameRe = regexp.MustCompile(`^[a-z0-9][a-z0-9-]{0,63}$`)
	pkgNameRe = regexp.MustCompile(`^[a-z0-9][a-z0-9._-]{0,63}$`)
	semverRe  = regexp.MustCompile(`^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(-[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?(\+[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?$`)
	sha256Re  = regexp.MustCompile(`^[0-9a-f]{64}$`)
	// One comparator of a version range: an optional operator and a (partial) version, or `*`.
	// Ranges are comma separated, as in `>=1.2, <2`.
	comparatorRe = regexp.MustCompile(`^(\^|~|=|>=|<=|>|<)?\s*(\*|(0|[1-9]\d*)(\.(\*|(0|[1-9]\d*)(\.(\*|(0|[1-9]\d*)(-[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?(\+[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?))?))?)$`)
	depNameRe    = regexp.MustCompile(`^@([a-z0-9][a-z0-9-]{0,63})/([a-z0-9][a-z0-9._-]{0,63})$`)
)

// PackageManifest is the v2 `veld-package.toml` found at the tarball root.
type PackageManifest struct {
	Name        string            `toml:"name"`
	Version     string            `toml:"version"`
	Language    string            `toml:"language"`
	Description string            `toml:"description"`
	Files       map[string]string `toml:"files"`
	// Dependencies maps `@org/name` to a semver range (the package's own
	// `[dependencies]`, written by `veld publish`).
	Dependencies map[string]string `toml:"dependencies"`
	// Service is the optional [service] table. Its presence makes the package
	// a service; without it the package's kind is unknown.
	Service *ServiceSection `toml:"service"`
	// Check is the optional [check] table: the publish tool's breaking-change
	// verdict for a service. Signatures is the optional [signatures] table, the
	// per-operation signatures, stored verbatim. Both apply to services only.
	Check      *CheckSection     `toml:"check"`
	Signatures map[string]string `toml:"signatures"`
}

// ServiceSection is the [service] table of veld-package.toml.
type ServiceSection struct {
	// Consumes lists the @org/name services this service calls.
	Consumes []string `toml:"consumes"`
}

// ValidateNames checks the org/name/version triple from the publish form. The
// values become storage keys, so they must be path safe.
func ValidateNames(org, name, version string) error {
	if !orgNameRe.MatchString(org) {
		return errors.New("invalid org name")
	}
	if !pkgNameRe.MatchString(name) || strings.Contains(name, "..") {
		return errors.New("invalid package name")
	}
	if !semverRe.MatchString(version) {
		return errors.New("version must be semver (MAJOR.MINOR.PATCH)")
	}
	return nil
}

// Limits bound an uploaded package. Every field must be positive; the server
// fills unset values with DefaultLimits.
type Limits struct {
	UploadBytes   int64 // the compressed upload, as sent
	UnpackedBytes int64 // total decompressed bytes of all entries
	Files         int   // regular files; directory entries get the same separate cap
}

// DefaultLimits is used when the configuration sets no value: 5 MB upload,
// 20 MB unpacked, 1,000 files.
func DefaultLimits() Limits {
	return Limits{UploadBytes: 5 << 20, UnpackedBytes: 20 << 20, Files: 1000}
}

// The most a configured limit may be. The publish path adds a few bytes to a
// byte limit, so a limit near MaxInt64 would overflow; 1 TiB and 1,048,576
// files are far above any real package.
const (
	MaxLimitBytes int64 = 1 << 40
	MaxLimitFiles       = 1 << 20
)

// Valid reports whether every limit is positive and at most the cap.
func (l Limits) Valid() bool {
	return l.UploadBytes > 0 && l.UploadBytes <= MaxLimitBytes &&
		l.UnpackedBytes > 0 && l.UnpackedBytes <= MaxLimitBytes &&
		l.Files > 0 && l.Files <= MaxLimitFiles
}

// ValidatePackage treats the tarball as opaque except for the v2 manifest: it
// must contain veld-package.toml whose identity matches the publish form and
// whose file checksums match the archive. Nothing is extracted.
func ValidatePackage(org, name, version string, tarball io.Reader, lim Limits) (*PackageManifest, error) {
	gz, err := gzip.NewReader(tarball)
	if err != nil {
		return nil, errors.New("tarball is not valid gzip")
	}
	defer gz.Close()
	tr := tar.NewReader(io.LimitReader(gz, lim.UnpackedBytes+1))

	var manifest *PackageManifest
	sums := map[string]string{}
	seen := map[string]bool{}
	files, dirs := 0, 0
	var total int64
	for {
		hdr, err := tr.Next()
		if err == io.EOF {
			break
		}
		if err != nil {
			return nil, errors.New("tarball is corrupt or exceeds the size limit")
		}
		if hdr.Typeflag == tar.TypeDir {
			dirs++
			if dirs > lim.Files {
				return nil, errors.New("tarball has too many entries")
			}
			// Directories are not extracted, but their names get the same rule.
			if err := checkEntryName(strings.TrimSuffix(hdr.Name, "/")); err != nil {
				return nil, err
			}
			continue
		}
		if hdr.Typeflag != tar.TypeReg {
			return nil, fmt.Errorf("tarball entry %q is not a regular file", hdr.Name)
		}
		if err := checkEntryName(hdr.Name); err != nil {
			return nil, err
		}
		files++
		if files > lim.Files {
			return nil, errors.New("tarball has too many entries")
		}
		if err := checkSize(hdr, lim.UnpackedBytes-total); err != nil {
			return nil, err
		}
		// A repeated name is ambiguous: an extractor may keep either copy, so
		// the digest checked here could differ from the bytes a client installs.
		if seen[hdr.Name] {
			return nil, fmt.Errorf("tarball lists %q more than once", hdr.Name)
		}
		seen[hdr.Name] = true
		h := sha256.New()
		isManifest := hdr.Name == manifestFileName
		if isManifest {
			if hdr.Size > maxManifestBytes {
				return nil, errors.New("manifest too large")
			}
			buf := &limitedBuffer{limit: maxManifestBytes}

			n, err := io.Copy(io.MultiWriter(h, buf), tr)
			if err != nil {
				return nil, errors.New("tarball is corrupt")
			}
			total += n
			m := &PackageManifest{}
			if _, err := toml.Decode(string(buf.b), m); err != nil {
				return nil, fmt.Errorf("invalid %s: %v", manifestFileName, err)
			}
			manifest = m
			continue
		}
		n, err := io.Copy(h, io.LimitReader(tr, lim.UnpackedBytes-total+1))
		if err != nil {
			return nil, errors.New("tarball is corrupt or exceeds the size limit")
		}
		total += n
		if total > lim.UnpackedBytes {
			return nil, errors.New("tarball unpacks to more than the size limit")
		}
		sums[hdr.Name] = hex.EncodeToString(h.Sum(nil))
	}
	if manifest == nil {
		return nil, fmt.Errorf("package is missing %s", manifestFileName)
	}
	if err := checkManifest(manifest, org, name, version, sums); err != nil {
		return nil, err
	}
	return manifest, nil
}

// checkSize refuses a sparse entry and any entry whose declared size does not
// fit in the remaining unpacked budget, before a byte of it is read: the reader
// expands holes above the gzip-level limit, so hashing them would cost CPU
// without bound.
func checkSize(hdr *tar.Header, remaining int64) error {
	for k := range hdr.PAXRecords {
		if strings.HasPrefix(k, "GNU.sparse.") {
			return fmt.Errorf("tarball entry %q is a sparse file", hdr.Name)
		}
	}
	if hdr.Size < 0 || hdr.Size > remaining {
		return errors.New("tarball unpacks to more than the size limit")
	}
	return nil
}

func checkEntryName(n string) error {
	if len(n) > maxEntryNameBytes {
		return fmt.Errorf("tarball entry name is longer than %d bytes", maxEntryNameBytes)
	}
	if n == "" || strings.HasPrefix(n, "/") || strings.Contains(n, "\\") ||
		strings.Contains(n, ":") || strings.ContainsRune(n, 0) {
		return fmt.Errorf("unsafe tarball entry name %q", n)
	}
	if path.Clean(n) != n {
		return fmt.Errorf("unsafe tarball entry name %q", n)
	}
	for _, seg := range strings.Split(n, "/") {
		if seg == ".." {
			return fmt.Errorf("unsafe tarball entry name %q", n)
		}
	}
	return nil
}

func checkManifest(m *PackageManifest, org, name, version string, sums map[string]string) error {
	if want := "@" + org + "/" + name; m.Name != want {
		return fmt.Errorf("manifest name %q does not match published package %q", m.Name, want)
	}
	if m.Version != version {
		return fmt.Errorf("manifest version %q does not match published version %q", m.Version, version)
	}
	if m.Language != supportedLanguage {
		return fmt.Errorf("manifest language must be %q (Veld 2 packages only)", supportedLanguage)
	}
	if len(m.Description) > maxDescriptionSize {
		return errors.New("manifest description too long")
	}
	if err := checkDependencies(m, org, name); err != nil {
		return err
	}
	if err := checkService(m, org, name); err != nil {
		return err
	}
	if err := validateSignatures(m.Signatures); err != nil {
		return err
	}
	for p, sum := range m.Files {
		if !sha256Re.MatchString(sum) {
			return fmt.Errorf("manifest checksum for %q is not a sha256 hex digest", p)
		}
		got, ok := sums[p]
		if !ok {
			return fmt.Errorf("manifest lists %q but the tarball does not contain it", p)
		}
		if got != sum {
			return fmt.Errorf("checksum mismatch for %q", p)
		}
	}
	for p := range sums {
		if _, ok := m.Files[p]; !ok {
			return fmt.Errorf("tarball file %q is not listed in the manifest", p)
		}
	}
	return nil
}

type limitedBuffer struct {
	b     []byte
	limit int
}

func (l *limitedBuffer) Write(p []byte) (int, error) {
	if len(l.b)+len(p) > l.limit {
		return 0, errors.New("manifest too large")
	}
	l.b = append(l.b, p...)
	return len(p), nil
}

// ValidRange reports whether r is a version range the registry clients can
// resolve: empty, `*`, `latest`, or comma separated comparators such as `^1.2`,
// `~1.2.3`, `>=1, <2`, `=1.0.0` or `1.*`.
func ValidRange(r string) bool {
	r = strings.TrimSpace(r)
	if r == "" || r == "latest" {
		return true
	}
	if len(r) > maxRangeLength {
		return false
	}
	for _, c := range strings.Split(r, ",") {
		if !comparatorRe.MatchString(strings.TrimSpace(c)) {
			return false
		}
	}
	return true
}

func checkDependencies(m *PackageManifest, org, name string) error {
	if len(m.Dependencies) > maxDependencies {
		return fmt.Errorf("manifest lists more than %d dependencies", maxDependencies)
	}
	self := "@" + org + "/" + name
	for dep, rng := range m.Dependencies {
		if !depNameRe.MatchString(dep) || strings.Contains(dep, "..") {
			return fmt.Errorf("dependency %q is not a valid package name (@org/name)", dep)
		}
		if dep == self {
			return fmt.Errorf("package %q cannot depend on itself", self)
		}
		if !ValidRange(rng) {
			return fmt.Errorf("dependency %q has an invalid version range %q", dep, rng)
		}
	}
	return nil
}

// checkService checks the optional [service] table. It names the services
// the package consumes; each must be a valid package name, other than the
// package itself, and listed once.
func checkService(m *PackageManifest, org, name string) error {
	if m.Service == nil {
		return nil
	}
	if len(m.Service.Consumes) > maxDependencies {
		return fmt.Errorf("[service] lists more than %d consumed services", maxDependencies)
	}
	self := "@" + org + "/" + name
	seen := map[string]bool{}
	for _, svc := range m.Service.Consumes {
		if !depNameRe.MatchString(svc) || strings.Contains(svc, "..") {
			return fmt.Errorf("service consumes %q, which is not a valid package name (@org/name)", svc)
		}
		if svc == self {
			return fmt.Errorf("service %q cannot consume itself", self)
		}
		if seen[svc] {
			return fmt.Errorf("service consumes %q more than once", svc)
		}
		seen[svc] = true
	}
	return nil
}

// CheckSection is the [check] table of veld-package.toml.
type CheckSection struct {
	// Breaking is true when the publish tool found a breaking change against the
	// previous published contract.
	Breaking bool `toml:"breaking"`
}

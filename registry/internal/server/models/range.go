package models

import (
	"errors"
	"fmt"
	"strconv"
	"strings"
)

// maxRangeText bounds a range the bulk deprecation accepts.
const maxRangeText = 128

// Range is a version range with the meaning the Rust client gives it (Cargo's
// VersionReq): comma separated comparators, all of which must match. A bare
// version such as `1.2` is a caret range. A pre-release version matches only
// when some comparator names a pre-release of the same major.minor.patch.
type Range struct {
	comparators []comparator
}

type comparator struct {
	op    string // "*", "=", ">", ">=", "<", "<=", "~", "^"
	parts [3]int // major, minor, patch; missing parts are zero
	n     int    // how many parts were written (1 to 3)
	pre   string // pre-release, only with n == 3
}

// ParseRange reads a range. It accepts what the registry's range check accepts
// and rejects an empty range or one that is not a comparator list.
func ParseRange(text string) (Range, error) {
	text = strings.TrimSpace(text)
	if text == "" || len(text) > maxRangeText {
		return Range{}, errors.New("version range must be 1 to 128 characters")
	}
	var r Range
	for _, part := range strings.Split(text, ",") {
		c, err := parseComparator(strings.TrimSpace(part))
		if err != nil {
			return Range{}, err
		}
		r.comparators = append(r.comparators, c)
	}
	return r, nil
}

var operators = []string{">=", "<=", "=", ">", "<", "~", "^"}

func parseComparator(s string) (comparator, error) {
	op := "^"
	for _, candidate := range operators {
		if strings.HasPrefix(s, candidate) {
			op = candidate
			s = strings.TrimSpace(s[len(candidate):])
			break
		}
	}
	if s == "*" {
		return comparator{op: "*"}, nil
	}
	c := comparator{op: op}
	if i := strings.IndexByte(s, '-'); i >= 0 {
		c.pre = s[i+1:]
		s = s[:i]
		if c.pre == "" {
			return comparator{}, fmt.Errorf("range %q has an empty pre-release", s)
		}
	}
	fields := strings.Split(s, ".")
	if len(fields) > 3 {
		return comparator{}, fmt.Errorf("range comparator %q has too many parts", s)
	}
	wildcard := false
	for i, f := range fields {
		if f == "*" {
			if i == 0 || wildcard {
				return comparator{}, fmt.Errorf("range comparator %q has a misplaced *", s)
			}
			wildcard = true
			continue
		}
		if wildcard {
			return comparator{}, fmt.Errorf("range comparator %q has a part after *", s)
		}
		n, err := strconv.Atoi(f)
		if err != nil || n < 0 || f == "" {
			return comparator{}, fmt.Errorf("range comparator %q is not a version", s)
		}
		c.parts[i] = n
		c.n = i + 1
	}
	if c.n == 0 {
		return comparator{}, fmt.Errorf("range comparator %q is not a version", s)
	}
	if wildcard {
		if c.pre != "" || (op != "^" && op != "=" && op != "~") {
			return comparator{}, fmt.Errorf("range comparator %q cannot use * with this operator", s)
		}
		c.op = "="
		c.pre = ""
	}
	if c.pre != "" && c.n != 3 {
		return comparator{}, fmt.Errorf("range comparator %q has a pre-release without a full version", s)
	}
	return c, nil
}

// Matches reports whether version (a semver string) is in the range.
func (r Range) Matches(version string) bool {
	major, minor, patch, pre := ParseSemver(version)
	if pre != "" && !r.namesPrerelease(major, minor, patch) {
		return false
	}
	for _, c := range r.comparators {
		if !c.matches(version) {
			return false
		}
	}
	return true
}

// namesPrerelease reports whether a comparator names a pre-release of
// major.minor.patch, which is what lets such a pre-release match at all.
func (r Range) namesPrerelease(major, minor, patch int) bool {
	for _, c := range r.comparators {
		if c.pre != "" && c.parts == [3]int{major, minor, patch} {
			return true
		}
	}
	return false
}

func (c comparator) matches(v string) bool {
	switch c.op {
	case "*":
		return true
	case ">":
		if c.n == 3 {
			return CompareSemver(v, c.low()) > 0
		}
		return CompareSemver(v, c.bump()) >= 0
	case ">=":
		return CompareSemver(v, c.low()) >= 0
	case "<":
		return CompareSemver(v, c.low()) < 0
	case "<=":
		if c.n == 3 {
			return CompareSemver(v, c.low()) <= 0
		}
		return CompareSemver(v, c.bump()) < 0
	case "=":
		if c.n == 3 {
			return CompareSemver(v, c.low()) == 0
		}
		return CompareSemver(v, c.low()) >= 0 && CompareSemver(v, c.bump()) < 0
	case "~":
		return CompareSemver(v, c.low()) >= 0 && CompareSemver(v, c.bump()) < 0
	case "^":
		return CompareSemver(v, c.low()) >= 0 && CompareSemver(v, c.caretHigh()) < 0
	}
	return false
}

// low is the lowest version the comparator names, with missing parts zero.
func (c comparator) low() string {
	s := fmt.Sprintf("%d.%d.%d", c.parts[0], c.parts[1], c.parts[2])
	if c.pre != "" {
		s += "-" + c.pre
	}
	return s
}

// bump is the first version past the last part the comparator wrote: 1 -> 2.0.0,
// 1.2 -> 1.3.0. It is the exclusive upper bound of a partial version.
func (c comparator) bump() string {
	if c.n == 1 {
		return fmt.Sprintf("%d.0.0", c.parts[0]+1)
	}
	return fmt.Sprintf("%d.%d.0", c.parts[0], c.parts[1]+1)
}

// caretHigh is the exclusive upper bound of a caret range, Cargo's rules:
// ^1.2.3 -> <2.0.0, ^0.2.3 -> <0.3.0, ^0.0.3 -> <0.0.4, ^0.0 -> <0.1.0.
func (c comparator) caretHigh() string {
	switch {
	case c.parts[0] > 0 || c.n == 1:
		return fmt.Sprintf("%d.0.0", c.parts[0]+1)
	case c.n == 2 || c.parts[1] > 0:
		return fmt.Sprintf("0.%d.0", c.parts[1]+1)
	default:
		return fmt.Sprintf("0.0.%d", c.parts[2]+1)
	}
}

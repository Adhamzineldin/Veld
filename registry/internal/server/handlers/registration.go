package handlers

import (
	"errors"
	"fmt"
	"regexp"
	"strings"
)

// Registration modes. Who may create an account on the registry:
//   - open: anyone;
//   - domain: anyone whose email address is at one of the listed domains;
//   - closed: nobody, an administrator creates the accounts.
const (
	RegistrationOpen   = "open"
	RegistrationDomain = "domain"
	RegistrationClosed = "closed"
)

var domainRe = regexp.MustCompile(`^[a-z0-9-]+(\.[a-z0-9-]+)+$`)

// Registration is the account-creation policy. The zero value is closed.
type Registration struct {
	Mode    string   // open, domain or closed
	Domains []string // lower-case domains for domain mode; ignored otherwise
}

// NewRegistration checks a mode and its domains and returns the policy in its
// normal form. An empty mode means closed. Domains are trimmed, lower-cased
// and may be written with a leading "@".
func NewRegistration(mode string, domains []string) (Registration, error) {
	mode = strings.ToLower(strings.TrimSpace(mode))
	switch mode {
	case "":
		return Registration{Mode: RegistrationClosed}, nil
	case RegistrationOpen, RegistrationClosed:
		return Registration{Mode: mode}, nil
	case RegistrationDomain:
		clean, err := cleanDomains(domains)
		if err != nil {
			return Registration{}, err
		}
		return Registration{Mode: mode, Domains: clean}, nil
	}
	return Registration{}, fmt.Errorf("registration mode must be open, domain or closed, not %q", mode)
}

func cleanDomains(domains []string) ([]string, error) {
	var clean []string
	for _, d := range domains {
		d = strings.TrimPrefix(strings.ToLower(strings.TrimSpace(d)), "@")
		if d == "" {
			continue
		}
		if !domainRe.MatchString(d) {
			return nil, fmt.Errorf("registration domain %q is not a domain name", d)
		}
		clean = append(clean, d)
	}
	if len(clean) == 0 {
		return nil, errors.New("registration mode domain needs at least one domain (REGISTRATION_DOMAINS)")
	}
	return clean, nil
}

// CheckMode refuses every registration when the registry is closed. It runs
// before the request body is read.
func (r Registration) CheckMode() error {
	if r.Mode == RegistrationOpen || r.Mode == RegistrationDomain {
		return nil
	}
	return errors.New("registration is closed on this registry; ask an administrator to create your account")
}

// CheckEmail refuses an address outside the allowed domains in domain mode.
// The address must already be normalised (lower case, trimmed).
func (r Registration) CheckEmail(email string) error {
	if r.Mode != RegistrationDomain {
		return nil
	}
	at := strings.LastIndex(email, "@")
	domain := ""
	if at >= 0 {
		domain = email[at+1:]
	}
	for _, allowed := range r.Domains {
		if domain == allowed {
			return nil
		}
	}
	return fmt.Errorf("registration is limited to email addresses at: %s", strings.Join(r.Domains, ", "))
}

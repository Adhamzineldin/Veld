package ratelimit

import (
	"fmt"
	"time"
)

// Limits are the configured allowances, as counts. A zero count takes its
// default. The windows are part of each setting's name: "per minute",
// "per hour", and failures over a 15-minute window.
type Limits struct {
	LoginPerIP        int `json:"login_per_ip_per_minute"`
	LoginFailures     int `json:"login_failures_per_account"`
	RegisterPerIP     int `json:"register_per_ip_per_hour"`
	TwoFactorFailures int `json:"two_factor_failures_per_account"`
	TokensPerAccount  int `json:"tokens_per_account_per_hour"`
	PublishPerToken   int `json:"publish_per_token_per_hour"`
	// ResendVerification is per account and hour. The environment variable
	// RATE_RESEND_VERIFICATION overrides the file value.
	ResendVerification int `json:"resend_verification_per_account_per_hour"`
	// Invitations is per account and hour. The environment variable
	// RATE_INVITATIONS_PER_ACCOUNT overrides the file value.
	Invitations int `json:"invitations_per_account_per_hour"`
}

// FailureWindow is the window over which failed logins and failed 2FA codes count.
const FailureWindow = 15 * time.Minute

// Default counts, used when a Limits field is zero.
const (
	DefaultLoginPerIP         = 10
	DefaultLoginFailures      = 5
	DefaultRegisterPerIP      = 5
	DefaultTwoFactorFailures  = 5
	DefaultTokensPerAccount   = 20
	DefaultPublishPerToken    = 30
	DefaultResendVerification = 5
	DefaultInvitations        = 20
)

// WithDefaults returns l with every zero count replaced by its default.
func (l Limits) WithDefaults() Limits {
	return Limits{
		LoginPerIP:         orDefault(l.LoginPerIP, DefaultLoginPerIP),
		LoginFailures:      orDefault(l.LoginFailures, DefaultLoginFailures),
		RegisterPerIP:      orDefault(l.RegisterPerIP, DefaultRegisterPerIP),
		TwoFactorFailures:  orDefault(l.TwoFactorFailures, DefaultTwoFactorFailures),
		TokensPerAccount:   orDefault(l.TokensPerAccount, DefaultTokensPerAccount),
		PublishPerToken:    orDefault(l.PublishPerToken, DefaultPublishPerToken),
		ResendVerification: orDefault(l.ResendVerification, DefaultResendVerification),
		Invitations:        orDefault(l.Invitations, DefaultInvitations),
	}
}

func orDefault(v, def int) int {
	if v == 0 {
		return def
	}
	return v
}

// LoginIP is the rule for login attempts from one client address.
func (l Limits) LoginIP() Rule { return Rule{Limit: l.LoginPerIP, Window: time.Minute} }

// LoginFailed is the rule for failed passwords on one account.
func (l Limits) LoginFailed() Rule { return Rule{Limit: l.LoginFailures, Window: FailureWindow} }

// RegisterIP is the rule for registrations from one client address.
func (l Limits) RegisterIP() Rule { return Rule{Limit: l.RegisterPerIP, Window: time.Hour} }

// TwoFactorFailed is the rule for failed 2FA codes on one account.
func (l Limits) TwoFactorFailed() Rule {
	return Rule{Limit: l.TwoFactorFailures, Window: FailureWindow}
}

// TokensPerUser is the rule for creating API tokens, per account.
func (l Limits) TokensPerUser() Rule { return Rule{Limit: l.TokensPerAccount, Window: time.Hour} }

// ResendVerificationRule is the rule for asking for a new verification e-mail,
// per account.
func (l Limits) ResendVerificationRule() Rule {
	return Rule{Limit: l.ResendVerification, Window: time.Hour}
}

// InvitationsRule is the rule for creating organization invitations, per account.
func (l Limits) InvitationsRule() Rule { return Rule{Limit: l.Invitations, Window: time.Hour} }

// PublishRule is the rule for publishing with one API token.
func (l Limits) PublishRule() Rule { return Rule{Limit: l.PublishPerToken, Window: time.Hour} }

// Validate rejects a negative count. Zero is fine (it means the default); a
// negative count would be a rule that allows nothing, which locks everyone
// out of that action, so a typo in the config file is a start-up error.
func (l Limits) Validate() error {
	counts := []struct {
		key string
		n   int
	}{
		{"login_per_ip_per_minute", l.LoginPerIP},
		{"login_failures_per_account", l.LoginFailures},
		{"register_per_ip_per_hour", l.RegisterPerIP},
		{"two_factor_failures_per_account", l.TwoFactorFailures},
		{"tokens_per_account_per_hour", l.TokensPerAccount},
		{"publish_per_token_per_hour", l.PublishPerToken},
		{"resend_verification_per_account_per_hour", l.ResendVerification},
		{"invitations_per_account_per_hour", l.Invitations},
	}
	for _, c := range counts {
		if c.n < 0 {
			return fmt.Errorf("rate_limits.%s must not be negative, got %d", c.key, c.n)
		}
	}
	return nil
}

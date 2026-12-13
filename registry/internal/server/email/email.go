// Package email sends transactional emails via SMTP.
package email

import (
	"crypto/tls"
	"errors"
	"fmt"
	"html"
	"log"
	"net"
	"net/smtp"
	"regexp"
	"strconv"
	"strings"
	"time"
)

// Config holds SMTP connection settings.
type Config struct {
	Host     string `json:"host"`
	Port     int    `json:"port"`
	Username string `json:"username"`
	Password string `json:"password"`
	From     string `json:"from"` // e.g. "Veld Registry <noreply@registry.veld.dev>"
}

// Enabled returns true when SMTP is configured.
func (c Config) Enabled() bool { return c.Host != "" && c.From != "" }

// loginAuth implements the LOGIN auth mechanism required by Office 365 / Exchange Online.
// Go's standard smtp.PlainAuth only supports PLAIN, which Office 365 rejects with
// "504 5.7.4 Unrecognized authentication type".
type loginAuth struct {
	username, password string
}

func (a *loginAuth) Start(server *smtp.ServerInfo) (string, []byte, error) {
	// The same rule as smtp.PlainAuth: never send credentials in clear text,
	// except to a mail server on this machine.
	if err := credentialsAllowed(server.TLS, server.Name); err != nil {
		return "", nil, err
	}
	return "LOGIN", []byte(a.username), nil
}

// errNoTLS means the connection is not encrypted, so credentials are not sent.
var errNoTLS = errors.New("smtp: the server offers no TLS; refusing to send credentials in clear text")

// credentialsAllowed reports whether SMTP credentials may be sent: only over
// TLS, or to localhost.
func credentialsAllowed(tlsOn bool, host string) error {
	if tlsOn || host == "localhost" || host == "127.0.0.1" || host == "::1" {
		return nil
	}
	return errNoTLS
}

// sendDeadline bounds a whole SMTP conversation, so a stalled server cannot
// hang the goroutine that sends the email.
const sendDeadline = 2 * time.Minute

func (a *loginAuth) Next(fromServer []byte, more bool) ([]byte, error) {
	if more {
		prompt := strings.TrimSpace(string(fromServer))
		switch strings.ToLower(prompt) {
		case "username:":
			return []byte(a.username), nil
		case "password:":
			return []byte(a.password), nil
		default:
			return nil, fmt.Errorf("unexpected LOGIN prompt: %q", prompt)
		}
	}
	return nil, nil
}

// Send delivers an HTML email. Returns nil if SMTP is not configured (silent skip).
func Send(cfg Config, to, subject, htmlBody string) error {
	return redactRecipient(deliver(cfg, to, subject, htmlBody), to)
}

// deliver does the SMTP conversation. Its errors may echo the recipient, so
// Send removes the address before any caller can log the error.
func deliver(cfg Config, to, subject, htmlBody string) error {
	if !cfg.Enabled() {
		log.Printf("[smtp] Send skipped — SMTP not configured")
		return nil
	}
	port := cfg.Port
	if port == 0 {
		port = 587
	}
	// net.JoinHostPort brackets IPv6 literals correctly; fmt.Sprintf("%s:%d") does not.
	addr := net.JoinHostPort(cfg.Host, strconv.Itoa(port))
	log.Printf("[smtp] connecting to %s", addr)

	msg := strings.Join([]string{
		"From: " + cfg.From,
		"To: " + to,
		"Subject: " + subject,
		"MIME-Version: 1.0",
		"Content-Type: text/html; charset=UTF-8",
		"",
		htmlBody,
	}, "\r\n")

	fromAddr := cfg.From
	if i := strings.Index(fromAddr, "<"); i >= 0 {
		fromAddr = strings.Trim(fromAddr[i:], "<> ")
	}

	// Connect to the SMTP server
	conn, err := net.DialTimeout("tcp", addr, 30*time.Second)
	if err != nil {
		log.Printf("[smtp] ERROR dial %s: %v", addr, err)
		return fmt.Errorf("smtp dial: %w", err)
	}
	if err := conn.SetDeadline(time.Now().Add(sendDeadline)); err != nil {
		conn.Close()
		return fmt.Errorf("smtp deadline: %w", err)
	}

	client, err := smtp.NewClient(conn, cfg.Host)
	if err != nil {
		conn.Close()
		smtpFailure("creating SMTP client", err, to)
		return fmt.Errorf("smtp client: %w", err)
	}
	defer client.Close()

	// STARTTLS — required by Office 365 on port 587
	tlsOn := false
	if ok, _ := client.Extension("STARTTLS"); ok {
		log.Printf("[smtp] STARTTLS supported — upgrading connection")
		tlsCfg := &tls.Config{ServerName: cfg.Host}
		if err := client.StartTLS(tlsCfg); err != nil {
			smtpFailure("STARTTLS", err, to)
			return fmt.Errorf("smtp starttls: %w", err)
		}
		tlsOn = true
	} else {
		log.Printf("[smtp] STARTTLS not advertised")
	}
	if cfg.Username != "" {
		if err := credentialsAllowed(tlsOn, cfg.Host); err != nil {
			log.Printf("[smtp] ERROR %v (host %s)", err, cfg.Host)
			return err
		}
	}

	// Authenticate — try LOGIN first (Office 365), fall back to PLAIN
	if cfg.Username != "" {
		var authErr error

		// Check which mechanisms the server advertises
		authMechs := ""
		if ok, mechs := client.Extension("AUTH"); ok {
			authMechs = mechs
		}
		log.Printf("[smtp] server AUTH mechanisms: %q", authMechs)

		if strings.Contains(strings.ToUpper(authMechs), "LOGIN") {
			log.Printf("[smtp] using LOGIN auth")
			authErr = client.Auth(&loginAuth{cfg.Username, cfg.Password})
		} else if strings.Contains(strings.ToUpper(authMechs), "PLAIN") {
			log.Printf("[smtp] using PLAIN auth")
			authErr = client.Auth(smtp.PlainAuth("", cfg.Username, cfg.Password, cfg.Host))
		} else {
			// Server didn't advertise known mechanisms — try LOGIN anyway
			log.Printf("[smtp] no recognized AUTH mechanism in %q — trying LOGIN", authMechs)
			authErr = client.Auth(&loginAuth{cfg.Username, cfg.Password})
		}

		if authErr != nil {
			log.Printf("[smtp] ERROR auth: %v", authErr)
			return fmt.Errorf("smtp auth: %w", authErr)
		}
		log.Printf("[smtp] authenticated successfully")
	} else {
		log.Printf("[smtp] no auth credentials configured — skipping auth")
	}

	// Set sender and recipient
	if err := client.Mail(fromAddr); err != nil {
		smtpFailure("MAIL FROM", err, to)
		return fmt.Errorf("smtp mail from: %w", err)
	}
	if err := client.Rcpt(to); err != nil {
		smtpFailure("RCPT TO", err, to)
		return fmt.Errorf("smtp rcpt to: %w", err)
	}

	// Write the message body
	w, err := client.Data()
	if err != nil {
		smtpFailure("DATA", err, to)
		return fmt.Errorf("smtp data: %w", err)
	}
	if _, err := w.Write([]byte(msg)); err != nil {
		smtpFailure("writing body", err, to)
		return fmt.Errorf("smtp write: %w", err)
	}
	if err := w.Close(); err != nil {
		smtpFailure("closing body", err, to)
		return fmt.Errorf("smtp close: %w", err)
	}

	if err := client.Quit(); err != nil {
		// Quit error is non-fatal — message was already accepted
		log.Printf("[smtp] QUIT warning: %v", err)
	}

	log.Printf("[smtp] mail delivered successfully")
	return nil
}

// ── Email templates ────────────────────────────────────────────────────────────
//
// Every value is HTML-escaped before it goes into a body: a username is chosen
// by whoever registers, so unescaped it could put attacker HTML (links,
// buttons) into a registry-branded email.

func VerificationEmail(username, verifyURL string) string {
	return fmt.Sprintf(`<!DOCTYPE html>
<html>
<body style="font-family:system-ui,sans-serif;background:#0d1117;color:#e6edf3;padding:40px 20px;margin:0">
  <div style="max-width:480px;margin:0 auto;background:#161b22;border:1px solid #30363d;border-radius:12px;padding:32px">
    <div style="font-size:24px;font-weight:800;color:#6366f1;margin-bottom:8px">⬡ Veld Registry</div>
    <h2 style="margin:0 0 16px;font-size:18px">Verify your email address</h2>
    <p style="color:#8b949e;margin:0 0 24px">Hi %s, click the button below to verify your email and activate your account.</p>
    <a href="%s" style="display:inline-block;background:#6366f1;color:#fff;padding:12px 28px;border-radius:8px;text-decoration:none;font-weight:600">Verify Email</a>
    <p style="color:#8b949e;font-size:12px;margin:24px 0 0">This link expires in 24 hours. If you didn't create an account, ignore this email.</p>
  </div>
</body>
</html>`, html.EscapeString(username), html.EscapeString(verifyURL))
}

func WelcomeEmail(username string) string {
	return fmt.Sprintf(`<!DOCTYPE html>
<html>
<body style="font-family:system-ui,sans-serif;background:#0d1117;color:#e6edf3;padding:40px 20px;margin:0">
  <div style="max-width:480px;margin:0 auto;background:#161b22;border:1px solid #30363d;border-radius:12px;padding:32px">
    <div style="font-size:24px;font-weight:800;color:#6366f1;margin-bottom:8px">⬡ Veld Registry</div>
    <h2 style="margin:0 0 16px;font-size:18px">Welcome, %s!</h2>
    <p style="color:#8b949e;margin:0 0 16px">Your email has been verified. You can now create organisations, publish packages, and collaborate with your team.</p>
    <p style="color:#8b949e;margin:0">Start by creating an organisation and publishing your first contract.</p>
  </div>
</body>
</html>`, html.EscapeString(username))
}

// redactRecipient returns err with the recipient's address replaced, ignoring
// case: a server's reply often echoes the address it refused, possibly lowercased
// (rows stored before registration lowercased addresses), and logs must not carry it.
func redactRecipient(err error, to string) error {
	if err == nil || to == "" {
		return err
	}
	re, cerr := regexp.Compile("(?i)" + regexp.QuoteMeta(to))
	if cerr != nil {
		return errors.New("smtp error (details withheld)")
	}
	msg := err.Error()
	if !re.MatchString(msg) {
		return err
	}
	return errors.New(re.ReplaceAllLiteralString(msg, "<recipient>"))
}

// smtpFailure logs one failed SMTP step without the recipient address.
func smtpFailure(step string, err error, to string) {
	log.Printf("[smtp] ERROR %s: %v", step, redactRecipient(err, to))
}

// DeprecationEmail tells the owner of an organization that a version one of
// its packages depends on was deprecated. dependents names the owner's own
// packages that are affected; more counts the ones left out of the list.
func DeprecationEmail(username, pkg string, versions []string, message, sunset string, dependents []string, more int) string {
	var deps strings.Builder
	for _, d := range dependents {
		fmt.Fprintf(&deps, "<li>%s</li>", html.EscapeString(d))
	}
	if more > 0 {
		fmt.Fprintf(&deps, "<li>and %d more</li>", more)
	}
	sunsetLine := ""
	if sunset != "" {
		sunsetLine = fmt.Sprintf(`<p style="color:#8b949e;margin:0 0 16px">Planned end date: %s</p>`, html.EscapeString(sunset))
	}
	return fmt.Sprintf(`<!DOCTYPE html>
<html>
<body style="font-family:system-ui,sans-serif;background:#0d1117;color:#e6edf3;padding:40px 20px;margin:0">
  <div style="max-width:480px;margin:0 auto;background:#161b22;border:1px solid #30363d;border-radius:12px;padding:32px">
    <div style="font-size:24px;font-weight:800;color:#6366f1;margin-bottom:8px">⬡ Veld Registry</div>
    <h2 style="margin:0 0 16px;font-size:18px">%s was deprecated</h2>
    <p style="color:#8b949e;margin:0 0 16px">Hi %s, version(s) %s of %s, which your organization depends on, were deprecated.</p>
    <p style="color:#e6edf3;margin:0 0 16px">%s</p>
    %s
    <p style="color:#8b949e;margin:0 0 8px">Affected packages of yours:</p>
    <ul style="color:#8b949e;margin:0">%s</ul>
  </div>
</body>
</html>`, html.EscapeString(pkg), html.EscapeString(username), html.EscapeString(strings.Join(versions, ", ")),
		html.EscapeString(pkg), html.EscapeString(message), sunsetLine, deps.String())
}

// InvitationEmail tells a registered user that an organization invited them.
// They join only by accepting on the registry's invitations page.
func InvitationEmail(username, org, inviter, role, invitationsURL string) string {
	return fmt.Sprintf(`<!DOCTYPE html>
<html>
<body style="font-family:system-ui,sans-serif;background:#0d1117;color:#e6edf3;padding:40px 20px;margin:0">
  <div style="max-width:480px;margin:0 auto;background:#161b22;border:1px solid #30363d;border-radius:12px;padding:32px">
    <div style="font-size:24px;font-weight:800;color:#6366f1;margin-bottom:8px">⬡ Veld Registry</div>
    <h2 style="margin:0 0 16px;font-size:18px">You were invited to %s</h2>
    <p style="color:#8b949e;margin:0 0 24px">Hi %s, %s invited you to join the organization %s as %s. You are not a member until you accept.</p>
    <a href="%s" style="display:inline-block;background:#6366f1;color:#fff;padding:12px 28px;border-radius:8px;text-decoration:none;font-weight:600">View invitation</a>
    <p style="color:#8b949e;font-size:12px;margin:24px 0 0">The invitation expires in 14 days. If you do not know this organization, ignore this email.</p>
  </div>
</body>
</html>`, html.EscapeString(org), html.EscapeString(username), html.EscapeString(inviter),
		html.EscapeString(org), html.EscapeString(role), html.EscapeString(invitationsURL))
}

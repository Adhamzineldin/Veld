# OWASP ASVS Level 1 self-review: Veld registry

Date: 2026-12-13. Branch: `eyad/registry`. Scope: the Go registry in `registry/`
(server, handlers, auth, storage, db, email, CORS and security headers).

This is a self-review, not an audit. Control wording is paraphrased from
OWASP ASVS 5.0, grouped by chapter (V1 to V14). Check control numbers against
the official ASVS list before citing them outside the team.

Status key: **met** (code and a test cover it), **partly** (covered with a
known gap), **n/a** (control does not apply to this service), **not verified**
(not checked in this pass).

Evidence paths are relative to `registry/`. Test names are in
`internal/server` unless a path is given.

## Summary

- Met: 58 controls, partly: 8, n/a: 2, not verified: 1 (see the tables).
- Open gaps: CSRF relies on `SameSite=Lax` with no token (V3); the JWT secret
  is checked for length only (V3); TLS is terminated outside the process, so
  the service cannot enforce it alone (V9); a dependency scan reports
  Go standard library findings (V14, see below).
- Dependency scan (govulncheck): **17 standard library vulnerabilities are
  reported**, all fixed in newer Go toolchains (go1.27.2 to go1.27.5). Details
  in section 4. The CI step is advisory: it reports findings but does not fail the job.

## 1. Architecture, design and threat modelling (V1)

| Control | Status | Evidence |
|---|---|---|
| Authorization rules are declared in one place, per route | met | `internal/server/server.go:206-260` (route table with `public`, `anyCaller`, `sessionOnly`, and the scope requirements) |
| Security headers on every response | met | `internal/server/security.go:11-26`, `TestSecurityHeadersAreSetOnEveryResponse` |
| Production-only settings have safe defaults | met | Registration default closed (`cmd/veld-registry/settings.go:88-102`); rate limits default on (`internal/server/ratelimit/limits.go`) |

## 2. Authentication (V2)

| Control | Status | Evidence |
|---|---|---|
| Passwords have a minimum length (8) and a maximum (72 bytes, the bcrypt limit) | met | `internal/server/handlers/users.go:13-14`, `checkPassword` at `users.go:47` |
| Passwords are stored with a slow adaptive hash | met | bcrypt `DefaultCost`, `handlers/auth.go:76`; verified at `auth.go:317`, `auth.go:619` |
| Login is limited per client address | met | `TestLoginIsLimitedPerClientAddress`; limiter `handlers/throttle.go`, `ratelimit/` |
| Repeated password failures lock the account | met | `TestFailedPasswordsLockTheAccount`, `TestLockedAndFailCountFailuresOnly` |
| Login response time does not reveal whether an account exists | met | Dummy hash for unknown users, `handlers/auth.go:629-650` |
| Two-factor (TOTP) codes cannot be reused | met | Last accepted step stored, `db/db.go:115-128`; `TestTOTPCodeIsSpentOnce`, `TestCheckReplaceTOTP` |
| Two-factor failures lock the account | met | `TestTwoFactorFailuresLockTheAccount` |
| Password change needs the current password (and the second factor when on) | met | `handlers/password.go:15`, `password.go:39` |
| Registration can be closed or limited to company domains | met | `handlers/registration.go:31-77`; `TestRegistrationClosedRefusesEveryone`, `TestRegistrationDomainAllowsOnlyListedDomains` |
| Domain mode proves the address belongs to the company | partly | It compares the typed address only. Without SMTP nothing checks it; with SMTP an unverified account can sign in and do everything except publish. See the README. |
| Accounts are verified by email before publishing (when email is configured) | met | `handlers/packages.go:163`; `TestPublishNeedsVerifiedEmailWhenEmailIsConfigured`. Off when no SMTP is set, by design. |
| Registration is limited per client address | met | `TestRegistrationIsLimitedPerClientAddress` |
| Registration does not reveal whether an email or username is taken | partly | Known trade-off: `register` answers 409 "email or username already taken", so a caller can learn that an address or name exists (`handlers/auth.go:72`, `auth.go:83`). The per-address registration limit bounds the probing. |
| Username enumeration is blocked for non-members | met | `TestNonManagerCannotProbeUsernames`, `TestNonOwnerCannotProbeUsernames` |

## 3. Session management (V3)

| Control | Status | Evidence |
|---|---|---|
| Sessions are stored on the server and can be ended there | met | `db/sessions.go:9-35` (create, check, revoke); `TestLogoutEndsTheSessionOnTheServer`, `TestExpiredSessionIsRefused` |
| A password change ends every other session | met | `db/sessions.go:44` (`ChangePassword` keeps only the current session), `handlers/password.go:15` |
| Log out everywhere is available | met | `handlers/password.go:61` (`LogoutAll`) |
| Session cookie is HttpOnly, SameSite=Lax, and Secure over HTTPS | met | `handlers/auth.go:433-441`; `TestSessionCookieFlags` |
| Session JWTs are verified (signature in constant time, HS256 only, expiry, purpose) | met | `auth/token.go:111-135`; `TestVerifyJWT`, `TestJWTWithoutSessionIsRefused` |
| API tokens are random and stored only as a hash | met | `auth/token.go:20-33` (`crypto/rand`, SHA-256 hash); API tokens are unaffected by logout (`TestAPITokenIsUnaffectedByLogout`) |
| Session signing key has a minimum length | partly | `server.go:82` checks length (16 characters) only, not entropy |
| Cross-site request forgery | partly | The cookie is also accepted as a credential (`auth/middleware.go:139-151`). Protection is `SameSite=Lax` (`auth.go:441`); there is no CSRF token. |
| Idle session timeout | partly | Only an absolute lifetime (`auth.SessionTTL`); no idle timeout |

## 4. Dependency and supply chain (V14, V15)

govulncheck run locally on 2026-12-13 with `golang.org/x/vuln/cmd/govulncheck@v1.1.4`,
from `registry/`, on local toolchain go1.27.1.

| Result | Count | Notes |
|---|---|---|
| Vulnerabilities in the Go standard library that the code reaches | 17 | GO-2026-6603, 6605, 6607, 6608, 6610, 6611, 6612, 6613, 6617, 6809, 6859, 7037, 7038, 7039, 7049, 7051, 7052. Fixed in go1.27.2 to go1.27.5. |
| Vulnerabilities in imported packages (not called) | 2 | Reported, not reached |
| Vulnerabilities in required modules (not called) | 23 | Reported, not reached |

Status: **partly**. The scan is in CI (`.github/workflows/ci.yml`, step
"Registry vulnerability scan (govulncheck)"). It is advisory (`continue-on-error`): it lists the findings
but does not fail the job, so the Rust client tests and the end-to-end test still run. The
findings go away when the Go toolchain is moved to a release that includes the fixes. CI uses the Go version from
`registry/go.mod` (1.26), so the findings there may differ from the local run.
The fix is a toolchain bump, not a code change in this review.

## 5. Input validation (V5)

| Control | Status | Evidence |
|---|---|---|
| Organization, package and version names are validated | met | `handlers/validate.go:55` (`ValidateNames`), `handlers/orgnames.go`; `TestValidateNames`, `TestRegistrationValidation` |
| Uploaded tarballs: entry names must be relative, with no backslash, colon or NUL | met | `handlers/validate.go:172-176` (`checkEntryName`); `TestValidatePackageRejects` |
| Uploaded tarballs: file count, unpacked size and manifest checked | met | `handlers/validate.go:100` (`ValidatePackage`), `TestValidatePackageHonoursFileLimit`, `TestValidatePackageHonoursUnpackedLimit`, `TestDefaultFileLimitRejectsThousandOneFiles` |
| Upload size is capped before it is read | met | `handlers/packages.go:169` (`http.MaxBytesReader`); `TestPublishEnforcesConfiguredLimits` |
| JSON bodies have a size cap per route | met | `server.go:293-302, 320`; `TestOversizedJSONBodyIsRefused`, `TestWithLimitsCapsTheBody` |
| Version ranges and dependencies are validated | met | `validate.go:240` (`ValidRange`), `validate.go:256` (`checkDependencies`); `TestValidRange`, `TestValidatePackageRejectsBadDependencies` |
| Database queries use bound parameters | met | Placeholders in SQL, e.g. `db/db.go:119-121` (`totp_last_step=$2`). Only storage keys are built with `fmt.Sprintf` (`handlers/packages.go:114`), from validated names. |

## 6. Output encoding and injection (V1.2, V1.3)

| Control | Status | Evidence |
|---|---|---|
| Email bodies escape user-supplied values | met | `TestEmailBodiesEscapeUserValues` |
| The web UI escapes package data before it is put in HTML | partly | `handlers/web/app.js:241-250` uses `esc()`. Every sink (28 `esc(` uses) was not audited line by line in this pass. |
| Content-Security-Policy blocks inline script and foreign frames | met | `security.go:11` (`script-src 'self'`, `frame-ancestors 'none'`, `base-uri 'none'`) |
| Responses are not sniffed and do not leak the referrer | met | `security.go:23-24` (`nosniff`, `Referrer-Policy: no-referrer`) |

## 7. Access control (V4)

| Control | Status | Evidence |
|---|---|---|
| Every route states who may call it | met | `server.go:206-260` |
| Org membership and role are checked on every write | met | `auth/roles.go`, `handlers/orgs.go`; `TestOwnerTransfersToAMember`, `TestRefusedTransfersChangeNothing` |
| Private packages are visible only to members | met | `TestPrivatePackageIsVisibleOnlyToMembers`; `TestMemberEmailsAreHiddenFromNonMembers` |
| Only owners read the audit log | met | `TestOnlyOwnersReadTheAuditLog`, `TestReadScopeTokenCannotReadAuditLog` |
| Tokens are limited by scope, organization and expiry, and never exceed their parent | met | `auth/middleware.go:234-248` (`TokenAllowsOrg`, `TokenHasScope`), `auth/scope.go`; `TestAdminTokenChildCannotOutliveItsParent`, `TestAdminTokenChildIsBoundToTheParentsOrg`, `TestWriteTokenIsRefusedOnTokenRoutes` |
| The last owner of an org cannot be removed | met | `TestLastOwnerRaceKeepsAnOwner`, `TestConcurrentTransfersOneWins` |

## 8. Cryptography (V11)

| Control | Status | Evidence |
|---|---|---|
| Random values come from a cryptographically secure source | met | `auth/token.go:6, 22` (`crypto/rand`); `GenerateID` at `token.go:36-45` |
| Hashes are standard (SHA-256 for tokens and package digests) | met | `auth/token.go:32`; tarball digests in `handlers/packages.go` |
| The TOTP secret is protected at rest | not verified | Not checked in this pass |

## 9. Error handling and logging (V16)

| Control | Status | Evidence |
|---|---|---|
| Server errors return a generic message | met | `handlers/auth.go:68`, `handlers/audit.go:76`: `"server error"` |
| A panic in a handler is caught, logged and turned into a 500 | met | `requestlog.go:40` (`recover`); `TestPanickingHandlerStillLogsOneLine` |
| Request logs hold no credentials or bodies | met | `requestlog.go` (method, path, status, duration, request ID); `TestRequestLogIsOneJSONLineWithTheFields` |
| Email logs never hold an address, password or token | met | `TestEmailLogsNeverCarryAddressPasswordOrToken`; errors logged by user ID (`handlers/auth.go:362, 407`) |
| Security-relevant actions are audited without secrets | met | `db/audit.go`, `handlers/audit.go`; `TestPublishAuditHasNoSecrets`, `TestTOTPEnableAndDisableAreAudited`, `TestMemberChangesAreAudited` |
| Some handlers return the error text of domain validation to the caller | partly | e.g. `handlers/auth.go:47, 57, 61, 277` (`err.Error()` with 400/401/403). These are the package's own error values, not database errors. |

## 10. Files (V5.4)

| Control | Status | Evidence |
|---|---|---|
| Storage keys cannot escape the storage root | met | `internal/server/storage/storage.go:50-64` (`path`); `TestLocalRejectsKeysOutsideRoot`, `TestLocalRoundTrip` |
| Stored tarballs are content-checked against the manifest | met | `handlers/validate.go:188` (`checkManifest` with file sums) |
| Storage quotas per organization | met | `handlers/quota.go`, `TestOrgQuotaRefusesAndDeletingFreesSpace` |

## 11. Communications (V12)

| Control | Status | Evidence |
|---|---|---|
| Mail credentials are sent only over TLS (or to a local host) | met | `email/email.go:131-150` (STARTTLS, `credentialsAllowed`) |
| HSTS is sent only when the public base URL is HTTPS | met | `security.go:18-26`; `TestHSTSIsSentOnlyForAnHTTPSBaseURL` |
| TLS for client traffic | partly | The process serves plain HTTP. TLS is expected from the reverse proxy (`Caddy` in the planned Compose setup). Not verified in this repo state. |

## 12. Business logic (V11)

| Control | Status | Evidence |
|---|---|---|
| Concurrent publishes of one version keep one winner and do not delete it | met | `TestConcurrentPublishKeepsOnlyTheWinner` |
| A deleted version cannot be replaced with different bytes | met | `TestDeletedVersionIsATombstone`, `TestConcurrentDeleteOfOneVersion` |
| Publishing is rate limited per token | met | `TestPublishIsLimitedPerToken` |
| Token creation is rate limited per account | met | `TestTokenCreationIsLimitedPerAccount` |
| Ownership transfer is owner-only and atomic | met | `TestNewOwnerCanTransferOnAndOldOwnerCannot`, `TestConcurrentTransfersOneWins` |

## 13. Server configuration and operations (V13, V14)

| Control | Status | Evidence |
|---|---|---|
| CORS is an allow-list that is empty by default | met | `cors.go:20-80`; `TestNoAllowListMeansNoCORSHeaderAtAll`, `TestWildcardAndMalformedOriginsAreRejectedAtStartup` |
| Wildcard CORS origins are refused at start-up | met | `TestNewRejectsAWildcardBeforeTouchingTheDatabase` |
| HTTP timeouts are set | met | `server.go:155-157` (`ReadHeaderTimeout`, `IdleTimeout`); per-route read and write deadlines at `server.go:293-302` |
| Shutdown drains open requests | met | `TestServeDrainsOpenRequestsOnShutdown` |
| Secrets come from environment or config, not from the repo | partly | `cmd/veld-registry/settings.go:88-102` reads env and file. No secret scanning in CI was checked. |
| Dependency vulnerabilities are scanned in CI | partly | govulncheck step added; advisory, reports standard library findings without failing the job (section 4) |

## 14. Not applicable

| Control | Status | Reason |
|---|---|---|
| Uploaded files are executed or rendered as active content | n/a | Tarballs are stored and served as bytes; the server reads tarballs but never executes them |
| Third-party login (OAuth, SSO, WebAuthn) | n/a | Not offered |

## 15. Not verified in this pass

- TOTP secret encryption at rest (V6).
- Full review of every DOM sink in `handlers/web/app.js`.

## 16. Load test (measured 2026-12-13)

Test: `registry/loadtest/load_test.go` (build tag `loadtest`). It runs the server
in-process against the test PostgreSQL 17 (`veld-test-pg`), on a fresh database
per test. The package is 1,050,288 bytes (1.00 MiB).

Targets: publish a 1 MB package under 2 s; download under 500 ms; 50 concurrent
requests. The test asserts the medians for the single-request targets and the
p95 for the concurrent ones.

Warm run A (third execution, `go test -tags loadtest -v -count=1 ./loadtest/`):

| Measurement | min | median | p95 | max |
|---|---|---|---|---|
| Publish 1 MB, sequential (n=10) | 43 ms | 53 ms | 62 ms | 103 ms |
| Download 1 MB, sequential (n=10) | 10 ms | 12 ms | 14 ms | 32 ms |
| 50 concurrent downloads of 1 MB | 25 ms | 81 ms | 113 ms | 115 ms (wall 116 ms) |
| 50 concurrent publishes of 1 MB | 302 ms | 997 ms | 1.54 s | 1.62 s (wall 1.62 s) |

Warm run B (second execution):

| Measurement | min | median | p95 | max |
|---|---|---|---|---|
| Publish 1 MB, sequential (n=10) | 41 ms | 90 ms | 784 ms | 1.31 s |
| Download 1 MB, sequential (n=10) | 8 ms | 9 ms | 12 ms | 13 ms |
| 50 concurrent downloads of 1 MB | 21 ms | 224 ms | 239 ms | 241 ms (wall 245 ms) |
| 50 concurrent publishes of 1 MB | 429 ms | 1.03 s | 1.80 s | 1.88 s (wall 1.88 s) |

Cold run (first run after compiling; the concurrent-publish test failed):
50 concurrent publishes had median 1.32 s, p95 8.77 s, max 8.84 s (wall 8.85 s).
The cause was not identified. It was a single cold run, and the two warm runs
passed.

Result: the single-request targets are met in every run (publish median
under 0.1 s, download median under 15 ms). The 50-concurrent publish p95 is
under 2 s in both warm runs (1.54 s and 1.80 s) but close to the limit, and
it was 8.8 s in the cold run. Treat the concurrent publish target as **met with
a thin margin, and not yet stable across cold starts**.

## 17. Open items

1. Decide the Go toolchain bump so govulncheck reports no findings (section 4).
2. CSRF token or a stricter cookie policy (section 3).
3. Session idle timeout and a stronger JWT secret check (section 3).
4. Investigate the cold-start publish latency (section 16).
5. Verify TOTP secret encryption and the remaining web UI DOM sinks (section 15).

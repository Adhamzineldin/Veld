package handlers

import (
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"regexp"
	"strings"
	"testing"

	serverauth "github.com/Adhamzineldin/Veld/registry/internal/server/auth"
)

func webMux() *http.ServeMux {
	h := &WebHandler{}
	mux := http.NewServeMux()
	mux.HandleFunc("GET /assets/{file}", h.ServeAsset)
	mux.HandleFunc("/", h.ServeIndex)
	return mux
}

func get(t *testing.T, mux http.Handler, path string) (*httptest.ResponseRecorder, string) {
	t.Helper()
	rec := httptest.NewRecorder()
	mux.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, path, nil))
	body, _ := io.ReadAll(rec.Body)
	return rec, string(body)
}

var (
	inlineScript = regexp.MustCompile(`(?i)<script(\s[^>]*)?>`)
	srcScript    = regexp.MustCompile(`(?i)<script\s[^>]*\bsrc="([^"]+)"`)
)

func TestServedPageHasNoInlineScript(t *testing.T) {
	rec, page := get(t, webMux(), "/")
	if rec.Code != http.StatusOK || !strings.HasPrefix(rec.Header().Get("Content-Type"), "text/html") {
		t.Fatalf("GET / = %d %q", rec.Code, rec.Header().Get("Content-Type"))
	}
	for _, m := range inlineScript.FindAllStringSubmatch(page, -1) {
		if !strings.Contains(m[0], "src=") {
			t.Errorf("inline script in the page: %s", m[0])
		}
	}
	if strings.Contains(page, "cdn.jsdelivr.net") {
		t.Error("the page loads a third-party script, which the CSP blocks")
	}
}

// Every script the page references must be served as JavaScript. A catch-all
// route would answer any path with the HTML page, so the type is checked too.
func TestScriptsReferencedByThePageAreServedAsJavaScript(t *testing.T) {
	_, page := get(t, webMux(), "/")
	matches := srcScript.FindAllStringSubmatch(page, -1)
	if len(matches) == 0 {
		t.Fatal("the page references no scripts")
	}
	for _, m := range matches {
		src := m[1]
		if !strings.HasPrefix(src, "/assets/") {
			t.Errorf("script %q is not served from /assets/", src)
			continue
		}
		rec, body := get(t, webMux(), src)
		if rec.Code != http.StatusOK {
			t.Errorf("GET %s = %d", src, rec.Code)
			continue
		}
		if got := rec.Header().Get("Content-Type"); got != "text/javascript; charset=utf-8" {
			t.Errorf("GET %s Content-Type = %q", src, got)
		}
		if strings.HasPrefix(strings.TrimSpace(body), "<") {
			t.Errorf("GET %s returned markup, not script", src)
		}
	}
}

func TestUnknownAssetIsNotFound(t *testing.T) {
	for _, path := range []string{"/assets/secret.txt", "/assets/..%2findex.html"} {
		rec, body := get(t, webMux(), path)
		if rec.Code != http.StatusNotFound || strings.Contains(body, "<html") {
			t.Errorf("GET %s = %d, want a plain 404", path, rec.Code)
		}
	}
}

// The CSP forbids inline handlers, so neither the page nor the script may
// carry one; the script generates attributes that must not be handlers either.
var inlineHandler = regexp.MustCompile(`(?i)\son[a-z]+\s*=\s*\\?["']`)

// The guard must catch real handlers, or it proves nothing about the files.
func TestInlineHandlerGuardMatchesHandlers(t *testing.T) {
	for _, sample := range []string{
		`<button onclick="x">`,
		`<a onclick='x'>`,
		`b.innerHTML = "<i onerror=\"x\">"`,
	} {
		if !inlineHandler.MatchString(sample) {
			t.Errorf("guard missed %q", sample)
		}
	}
	if inlineHandler.MatchString(`<p class="online">x</p>`) {
		t.Error("guard flagged a plain attribute value")
	}
}

func TestNoInlineEventHandlers(t *testing.T) {
	_, page := get(t, webMux(), "/")
	_, script := get(t, webMux(), "/assets/app.js")
	for name, text := range map[string]string{"index.html": page, "app.js": script} {
		if m := inlineHandler.FindString(text); m != "" {
			t.Errorf("%s has an inline event handler: %q", name, m)
		}
	}
}

// Every action the page names must be one the script registers, so a
// renamed function cannot leave a dead button behind.
func TestEveryDeclaredActionIsRegistered(t *testing.T) {
	_, page := get(t, webMux(), "/")
	_, script := get(t, webMux(), "/assets/app.js")
	registry := regexp.MustCompile(`(?s)const ACTIONS = \{(.*?)\};`).FindStringSubmatch(script)
	if registry == nil {
		t.Fatal("app.js has no ACTIONS registry")
	}
	names := regexp.MustCompile(`\b\w+\b`).FindAllString(registry[1], -1)
	known := map[string]bool{}
	for _, n := range names {
		known[n] = true
	}
	used := regexp.MustCompile(`data-(?:click|input|change|enter)='\["(\w+)"`).FindAllStringSubmatch(page, -1)
	if len(used) == 0 {
		t.Fatal("the page declares no actions")
	}
	for _, m := range used {
		if !known[m[1]] {
			t.Errorf("action %q is used by the page but not registered in ACTIONS", m[1])
		}
	}
}

// A value that comes from the API reaches the DOM through esc(), so a bare
// property path in a template, like ${m.username}, is never allowed. The few
// listed here are numbers or tokens the script made itself.
var rawField = regexp.MustCompile(`\$\{\s*([A-Za-z_]\w*(?:\.\w+)+)\s*\}`)

var rawFieldAllowed = map[string]bool{
	"r.status": true, "versions.length": true, "r.count": true, "tok.token": true, "S.orgDetail.name": true,
}

func TestRawFieldGuardMatchesFields(t *testing.T) {
	for _, sample := range []string{"`<b>${m.username}</b>`", "`${i.invited_by}`"} {
		if !rawField.MatchString(sample) {
			t.Errorf("guard missed %q", sample)
		}
	}
	if rawField.MatchString("`${esc(m.username)}`") {
		t.Error("guard flagged an escaped value")
	}
}

func TestTemplatesNeverInsertRawAPIFields(t *testing.T) {
	_, script := get(t, webMux(), "/assets/app.js")
	for _, m := range rawField.FindAllStringSubmatch(script, -1) {
		if !rawFieldAllowed[m[1]] {
			t.Errorf("app.js puts %s into a template without esc(): %s", m[1], m[0])
		}
	}
}

var (
	apiCall      = regexp.MustCompile("api\\('(GET|POST|PATCH|PUT|DELETE)',\\s*(?:`([^`]*)`|'([^']*)')")
	interpolated = regexp.MustCompile(`\$\{([^{}]*)\}`)
	routeEntry   = regexp.MustCompile(`\{"(GET|POST|PATCH|PUT|DELETE) /api/v1(/[^"]*)"`)
)

// Every ${...} inside an API path is a URL segment, so it must go through enc().
func TestAPIPathSegmentsAreEncoded(t *testing.T) {
	_, script := get(t, webMux(), "/assets/app.js")
	for _, c := range apiCall.FindAllStringSubmatch(script, -1) {
		for _, in := range interpolated.FindAllStringSubmatch(c[2], -1) {
			if !strings.HasPrefix(strings.TrimSpace(in[1]), "enc(") {
				t.Errorf("API path %q has an unencoded segment %q", c[2], in[0])
			}
		}
	}
}

// Every API call the page makes must name a route the server registers, with
// the same method, so a typo or a removed route cannot leave a dead screen.
func TestEveryAPICallOfThePageHasARoute(t *testing.T) {
	src, err := os.ReadFile("../server.go")
	if err != nil {
		t.Fatal(err)
	}
	type route struct {
		method string
		re     *regexp.Regexp
	}
	var routes []route
	for _, m := range routeEntry.FindAllStringSubmatch(string(src), -1) {
		pat := regexp.MustCompile(`\\{[^/]*?\\}`).ReplaceAllString(regexp.QuoteMeta(m[2]), `[^/]+`)
		routes = append(routes, route{m[1], regexp.MustCompile("^" + pat + "$")})
	}
	if len(routes) < 30 {
		t.Fatalf("found only %d routes in server.go", len(routes))
	}
	_, script := get(t, webMux(), "/assets/app.js")
	calls := apiCall.FindAllStringSubmatch(script, -1)
	if len(calls) < 30 {
		t.Fatalf("found only %d API calls in app.js", len(calls))
	}
	for _, c := range calls {
		path := c[2] + c[3]
		path = interpolated.ReplaceAllString(path, "x")
		if strings.HasSuffix(path, "/") { // "/tokens/" + enc(id)
			path += "x"
		}
		if i := strings.IndexByte(path, '?'); i >= 0 {
			path = path[:i]
		}
		found := false
		for _, r := range routes {
			found = found || (r.method == c[1] && r.re.MatchString(path))
		}
		if !found {
			t.Errorf("app.js calls %s %s, which no route serves", c[1], path)
		}
	}
}

// Every action the script's own markup names must be registered in ACTIONS.
func TestEveryGeneratedActionIsRegistered(t *testing.T) {
	_, script := get(t, webMux(), "/assets/app.js")
	registry := regexp.MustCompile(`(?s)const ACTIONS = \{(.*?)\};`).FindStringSubmatch(script)
	if registry == nil {
		t.Fatal("app.js has no ACTIONS registry")
	}
	known := map[string]bool{}
	for _, n := range regexp.MustCompile(`\b\w+\b`).FindAllString(registry[1], -1) {
		known[n] = true
	}
	used := regexp.MustCompile(`act\('(?:click|input|change|enter)', '(\w+)'`).FindAllStringSubmatch(script, -1)
	if len(used) < 10 {
		t.Fatalf("found only %d generated actions", len(used))
	}
	for _, m := range used {
		if !known[m[1]] {
			t.Errorf("act() names %q, which ACTIONS does not register", m[1])
		}
	}
}

// Every scope name the token form sends must be one the server accepts, or
// creating a token with that box ticked fails with "unknown scope".
func TestTokenFormSendsOnlyKnownScopes(t *testing.T) {
	_, script := get(t, webMux(), "/assets/app.js")
	pushed := regexp.MustCompile(`scopes\.push\('([a-z]+)'\)`).FindAllStringSubmatch(script, -1)
	if len(pushed) == 0 {
		t.Fatal("no scopes.push('...') found in app.js")
	}
	for _, m := range pushed {
		if _, err := serverauth.ParseScopes([]string{m[1]}); err != nil {
			t.Errorf("token form sends scope %q: %v", m[1], err)
		}
	}
}

// The package page shows the server's latest_version, which skips yanked
// versions. versions[0] is just the first row, so a yanked or older version
// could be shown as latest.
func TestPackagePageShowsTheServersLatestVersion(t *testing.T) {
	_, script := get(t, webMux(), "/assets/app.js")
	if strings.Contains(script, "= versions[0]") {
		t.Error("app.js takes the latest version from versions[0]; use pkg.latest_version")
	}
	if !strings.Contains(script, "pkg.latest_version") {
		t.Error("app.js never reads pkg.latest_version on the package page")
	}
}

// The page teaches the Veld 2 CLI and config (spec/config.md, "Registry
// packages"): veld.toml, veld add, veld publish and use. The v1 names do not
// exist any more.
func TestPageTeachesTheVeld2CLI(t *testing.T) {
	_, page := get(t, webMux(), "/")
	_, script := get(t, webMux(), "/assets/app.js")
	for _, old := range []string{"veld.config.json", "veld pull", "veld push", "import @"} {
		if strings.Contains(page, old) {
			t.Errorf("index.html still says %q", old)
		}
		if strings.Contains(script, old) {
			t.Errorf("app.js still says %q", old)
		}
	}
}

// Code blocks hold multi-line snippets; without white-space: pre the lines
// run together into one.
func TestCodeBlocksKeepLineBreaks(t *testing.T) {
	_, page := get(t, webMux(), "/")
	rule := regexp.MustCompile(`\.code\{[^}]*\}`).FindString(page)
	if !strings.Contains(rule, "white-space:pre") {
		t.Errorf(".code rule %q does not keep line breaks", rule)
	}
}

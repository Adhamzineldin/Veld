package handlers

import (
	"io"
	"net/http"
	"net/http/httptest"
	"regexp"
	"strings"
	"testing"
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

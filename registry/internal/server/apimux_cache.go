package server

import (
	"net/http"
	"strings"
)

// apiNoStore marks every API answer ("/api" and "/api/...") "Cache-Control:
// no-store", so no cache keeps a session-bound or permission-bound answer. A
// successful package download keeps the headers its handler sets; its errors
// are still no-store.
func apiNoStore(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if !isAPIPath(r.URL.Path) {
			next.ServeHTTP(w, r)
			return
		}
		if isDownloadPath(r) {
			w = &noStoreOnError{ResponseWriter: w}
		} else {
			w.Header().Set("Cache-Control", "no-store")
		}
		next.ServeHTTP(w, r)
	})
}

// isDownloadPath matches GET /api/v1/packages/{org}/{name}/{version}/download.
func isDownloadPath(r *http.Request) bool {
	if r.Method != http.MethodGet && r.Method != http.MethodHead {
		return false
	}
	seg := strings.Split(strings.Trim(r.URL.Path, "/"), "/")
	return len(seg) == 7 && seg[1] == "v1" && seg[2] == "packages" && seg[6] == "download"
}

// noStoreOnError adds no-store to an answer of status 400 or above and leaves
// a successful one alone.
type noStoreOnError struct {
	http.ResponseWriter
	done bool
}

func (n *noStoreOnError) WriteHeader(code int) {
	n.mark(code)
	n.ResponseWriter.WriteHeader(code)
}

func (n *noStoreOnError) Write(p []byte) (int, error) {
	n.mark(http.StatusOK)
	return n.ResponseWriter.Write(p)
}

func (n *noStoreOnError) mark(code int) {
	if n.done {
		return
	}
	n.done = true
	if code >= 400 {
		n.Header().Set("Cache-Control", "no-store")
	}
}

func (n *noStoreOnError) Unwrap() http.ResponseWriter { return n.ResponseWriter }

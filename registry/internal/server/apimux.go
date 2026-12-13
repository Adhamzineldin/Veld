package server

import (
	"encoding/json"
	"net/http"
	"net/url"
	"strings"
)

// apiPrefix is the part of the path space that belongs to the JSON API. The
// website and its fallback own every other path.
const apiPrefix = "/api/"

// apiMethods are the methods tried to find which ones a path accepts.
var apiMethods = []string{
	http.MethodDelete, http.MethodGet, http.MethodHead,
	http.MethodPatch, http.MethodPost, http.MethodPut,
}

// registerAPIFallback answers any /api/ path no route matched. The mux has no
// route for it, so the web UI catch-all would otherwise serve the index page
// with 200. A known path with the wrong method answers 405 with an Allow
// header; an unknown path answers 404. Both are JSON.
func (s *Server) registerAPIFallback(ui http.HandlerFunc) {
	// "/api" itself is not under /api/: without this the mux would redirect it.
	s.mux.HandleFunc("/api", ui)
	s.mux.HandleFunc(apiPrefix, func(w http.ResponseWriter, r *http.Request) {
		if allow := s.allowedMethods(r); len(allow) > 0 {
			w.Header().Set("Allow", strings.Join(allow, ", "))
			writeAPIError(w, http.StatusMethodNotAllowed, "method not allowed")
			return
		}
		writeAPIError(w, http.StatusNotFound, "not found")
	})
}

// allowedMethods lists the methods with a real route at r's path, in order.
func (s *Server) allowedMethods(r *http.Request) []string {
	var allow []string
	for _, m := range apiMethods {
		probe := r.Clone(r.Context())
		probe.Method = m
		probe.URL = &url.URL{Path: r.URL.Path}
		if _, pattern := s.mux.Handler(probe); pattern != "" && pattern != apiPrefix {
			allow = append(allow, m)
		}
	}
	return allow
}

func writeAPIError(w http.ResponseWriter, code int, msg string) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(code)
	_ = json.NewEncoder(w).Encode(map[string]string{"error": msg})
}

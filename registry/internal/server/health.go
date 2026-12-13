package server

import (
	"context"
	"log"
	"net/http"
	"time"
)

// readyTimeout bounds the database check of /readyz, so a hung database
// answers 503 instead of holding the probe open.
const readyTimeout = 2 * time.Second

// registerHealth mounts the probes directly on the mux, outside the
// authorization table and any rate limit: an orchestrator must reach them
// without credentials, whatever the callers are doing.
func (s *Server) registerHealth() {
	s.mux.HandleFunc("/healthz", getOnly(healthz))
	s.mux.HandleFunc("/readyz", getOnly(s.readyz))
}

// getOnly answers 405 to any method but GET and HEAD. The probe paths are
// registered for every method so another method never falls through to the
// web UI catch-all.
func getOnly(next http.HandlerFunc) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		if r.Method != http.MethodGet && r.Method != http.MethodHead {
			w.Header().Set("Allow", "GET, HEAD")
			writeProbe(w, http.StatusMethodNotAllowed, "method not allowed")
			return
		}
		next(w, r)
	}
}

// healthz reports that the process is up and serving HTTP.
func healthz(w http.ResponseWriter, _ *http.Request) {
	writeProbe(w, http.StatusOK, "ok")
}

// readyz reports that the registry can serve requests, which needs the
// database. It answers 503 with no error text, so the probe leaks nothing.
func (s *Server) readyz(w http.ResponseWriter, r *http.Request) {
	ctx, cancel := context.WithTimeout(r.Context(), readyTimeout)
	defer cancel()
	if err := s.db.Ping(ctx); err != nil {
		log.Printf("readyz: database check failed: %v", err)
		writeProbe(w, http.StatusServiceUnavailable, "unavailable")
		return
	}
	writeProbe(w, http.StatusOK, "ready")
}

func writeProbe(w http.ResponseWriter, code int, status string) {
	w.Header().Set("Content-Type", "application/json")
	w.Header().Set("Cache-Control", "no-store")
	w.WriteHeader(code)
	_, _ = w.Write([]byte(`{"status":"` + status + `"}`))
}

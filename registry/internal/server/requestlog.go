package server

import (
	"context"
	"crypto/rand"

	"encoding/json"
	"io"
	"log/slog"
	"net/http"
	"regexp"
	"strings"
	"time"
)

// requestIDHeader names the header that carries a request's ID, in both
// directions: an upstream proxy may supply one, and the response always echoes it.
const requestIDHeader = "X-Request-ID"

// safeRequestID is the only shape of an incoming request ID that is kept.
// Anything else (too long, or with spaces, quotes or line breaks) is replaced,
// so a caller cannot write arbitrary text into the logs.
var safeRequestID = regexp.MustCompile(`^[A-Za-z0-9._-]{1,64}$`)

// newRequestLogger writes one JSON object per request to w.
func newRequestLogger(w io.Writer) *slog.Logger {
	return slog.New(slog.NewJSONHandler(w, nil))
}

// requestLog is the outermost middleware. It gives every request an ID, echoes
// it in the response, and logs one line when the request ends: method, path
// (never the query string), status, response bytes and duration in milliseconds.
func requestLog(logger *slog.Logger, next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		id := requestIDFrom(r.Header.Get(requestIDHeader))
		w.Header().Set(requestIDHeader, id)
		rec := &statusRecorder{ResponseWriter: w, status: http.StatusOK}
		start := time.Now()
		defer func() {
			// A panic is logged as a 500. When no response has started it is
			// answered with a JSON 500 carrying the request ID and the server
			// carries on; once the response has begun it is re-raised, so
			// net/http drops the connection. The panic value is never logged
			// or sent.
			p := recover()
			started := rec.wrote
			if p != nil && !started && p != http.ErrAbortHandler {
				rec.status = http.StatusInternalServerError
				writePanicResponse(rec, id, r)
			}
			logRequest(logger, id, r, rec, start)
			if p != nil && (started || p == http.ErrAbortHandler) {
				panic(p)
			}
		}()
		next.ServeHTTP(rec, r.WithContext(context.WithValue(r.Context(), requestIDKey{}, id)))
	})
}

func logRequest(logger *slog.Logger, id string, r *http.Request, rec *statusRecorder, start time.Time) {
	logger.Info("request",
		"request_id", id,
		"method", r.Method,
		"path", r.URL.Path,
		"status", rec.status,
		"bytes", rec.bytes,
		"duration_ms", time.Since(start).Milliseconds(),
	)
}

type requestIDKey struct{}

// requestIDFrom keeps a safe incoming ID, or makes a new one.
func requestIDFrom(incoming string) string {
	if safeRequestID.MatchString(incoming) {
		return incoming
	}
	return rand.Text() // 26 random base-32 characters from crypto/rand; never fails
}

// statusRecorder notes the status and the number of body bytes written.
// Unwrap lets http.ResponseController reach the connection, so the per-route
// deadlines set by withLimits still apply.
type statusRecorder struct {
	http.ResponseWriter
	status int
	bytes  int64
	wrote  bool
}

func (s *statusRecorder) WriteHeader(code int) {
	if !s.wrote {
		s.status = code
		s.wrote = true
	}
	s.ResponseWriter.WriteHeader(code)
}

func (s *statusRecorder) Write(p []byte) (int, error) {
	s.wrote = true
	n, err := s.ResponseWriter.Write(p)
	s.bytes += int64(n)
	return n, err
}

func (s *statusRecorder) Unwrap() http.ResponseWriter { return s.ResponseWriter }

// writePanicResponse answers a request whose handler panicked before it wrote
// anything: JSON 500 with the request ID, so a caller can quote it.
func writePanicResponse(w http.ResponseWriter, id string, r *http.Request) {
	h := w.Header()
	for _, k := range []string{"Content-Length", "Content-Encoding", "Content-Disposition", "ETag", "Last-Modified", "Allow"} {
		h.Del(k)
	}
	h.Set("Content-Type", "application/json")
	if strings.HasPrefix(r.URL.Path, "/api/") {
		h.Set("Cache-Control", "no-store")
	}
	w.WriteHeader(http.StatusInternalServerError)
	_ = json.NewEncoder(w).Encode(map[string]string{"error": "internal error", "request_id": id})
}

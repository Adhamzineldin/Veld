package server_test

import (
	"io"
	"net/http"
	"net/http/httptest"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server"
	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// probe calls one path on the handler and returns the status and body.
func probe(t *testing.T, h http.Handler, path string) (int, string) {
	t.Helper()
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, path, nil))
	body, _ := io.ReadAll(rec.Body)
	return rec.Code, string(body)
}

func TestHealthProbesFollowDatabase(t *testing.T) {
	e := servertest.Database(t)
	srv, err := server.New(server.Config{
		DSN:         e.DSN(),
		StoragePath: t.TempDir(),
		JWTSecret:   servertest.JWTSecret,
	})
	if err != nil {
		t.Fatalf("start registry: %v", err)
	}
	h := srv.Handler()

	if code, body := probe(t, h, "/healthz"); code != http.StatusOK || body != `{"status":"ok"}` {
		t.Fatalf("healthz = %d %s, want 200 ok", code, body)
	}
	if code, body := probe(t, h, "/readyz"); code != http.StatusOK || body != `{"status":"ready"}` {
		t.Fatalf("readyz with database = %d %s, want 200 ready", code, body)
	}

	srv.Close() // the database pool is closed: the process is up, the registry is not ready
	if code, body := probe(t, h, "/healthz"); code != http.StatusOK {
		t.Fatalf("healthz with database down = %d %s, want 200", code, body)
	}
	code, body := probe(t, h, "/readyz")
	if code != http.StatusServiceUnavailable || body != `{"status":"unavailable"}` {
		t.Fatalf("readyz with database down = %d %s, want 503 without detail", code, body)
	}
}

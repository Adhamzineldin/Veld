package server

import (
	"bytes"
	"encoding/json"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"
)

// discardRequests returns a request logger that writes nowhere.
func discardRequests() *slog.Logger { return slog.New(slog.NewJSONHandler(io.Discard, nil)) }

// logServer runs the request-log middleware around h and returns the logs it wrote.
func logServer(t *testing.T, h http.Handler) (*httptest.Server, *bytes.Buffer) {
	t.Helper()
	var logs bytes.Buffer
	ts := httptest.NewServer(requestLog(slog.New(slog.NewJSONHandler(&logs, nil)), h))
	t.Cleanup(ts.Close)
	return ts, &logs
}

func lastLogLine(t *testing.T, logs *bytes.Buffer) map[string]any {
	t.Helper()
	lines := strings.Split(strings.TrimSpace(logs.String()), "\n")
	var entry map[string]any
	if err := json.Unmarshal([]byte(lines[len(lines)-1]), &entry); err != nil {
		t.Fatalf("log line is not JSON: %v\n%s", err, logs.String())
	}
	return entry
}

func TestRequestLogIsOneJSONLineWithTheFields(t *testing.T) {
	h := http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.WriteHeader(http.StatusTeapot)
		_, _ = io.WriteString(w, "short and stout")
	})
	ts, logs := logServer(t, h)
	resp, err := http.Get(ts.URL + "/api/v1/packages?token=secret-value")
	if err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()

	entry := lastLogLine(t, logs)
	if entry["msg"] != "request" || entry["method"] != "GET" || entry["path"] != "/api/v1/packages" {
		t.Errorf("entry = %v", entry)
	}
	if entry["status"] != float64(http.StatusTeapot) || entry["bytes"] != float64(len("short and stout")) {
		t.Errorf("status/bytes = %v/%v", entry["status"], entry["bytes"])
	}
	if _, ok := entry["duration_ms"]; !ok {
		t.Errorf("no duration_ms in %v", entry)
	}
	if strings.Contains(logs.String(), "secret-value") || strings.Contains(logs.String(), "token=") {
		t.Errorf("the query string reached the log: %s", logs.String())
	}
	if id, _ := entry["request_id"].(string); id == "" || resp.Header.Get(requestIDHeader) != id {
		t.Errorf("request_id %q is not echoed in %s", id, requestIDHeader)
	}
}

func TestSafeIncomingRequestIDIsKept(t *testing.T) {
	ts, logs := logServer(t, http.HandlerFunc(func(http.ResponseWriter, *http.Request) {}))
	req, _ := http.NewRequest(http.MethodGet, ts.URL+"/", nil)
	req.Header.Set(requestIDHeader, "edge-proxy.abc_123")
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	if got := resp.Header.Get(requestIDHeader); got != "edge-proxy.abc_123" {
		t.Errorf("echoed ID = %q", got)
	}
	if got := lastLogLine(t, logs)["request_id"]; got != "edge-proxy.abc_123" {
		t.Errorf("logged ID = %v", got)
	}
}

func TestUnsafeIncomingRequestIDIsReplaced(t *testing.T) {
	ts, logs := logServer(t, http.HandlerFunc(func(http.ResponseWriter, *http.Request) {}))
	for _, bad := range []string{"has space", "quote\"x", strings.Repeat("a", 65), "slash/and;semi"} {
		req, _ := http.NewRequest(http.MethodGet, ts.URL+"/", nil)
		req.Header.Set(requestIDHeader, bad)
		resp, err := http.DefaultClient.Do(req)
		if err != nil {
			t.Fatal(err)
		}
		resp.Body.Close()
		got := resp.Header.Get(requestIDHeader)
		if got == bad || len(got) == 0 || len(got) > 64 || !safeRequestID.MatchString(got) {
			t.Errorf("incoming %q: echoed %q, want a fresh safe ID", bad, got)
		}
		if strings.Contains(logs.String(), bad) {
			t.Errorf("incoming %q reached the logs", bad)
		}
	}
}

// The status recorder must not hide the connection: per-route deadlines are set
// through http.ResponseController and would otherwise fail silently.
func TestStatusRecorderKeepsResponseControllerWorking(t *testing.T) {
	var setErr error
	h := http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		setErr = http.NewResponseController(w).SetWriteDeadline(time.Now().Add(time.Minute))
		w.WriteHeader(http.StatusOK)
	})
	ts, _ := logServer(t, h)
	resp, err := http.Get(ts.URL + "/")
	if err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	if setErr != nil {
		t.Fatalf("SetWriteDeadline through the request log: %v", setErr)
	}
}

// A panicking handler leaves its one log line, with status 500 and the request
// ID; the caller gets a JSON 500 with the same request ID, the server keeps
// running (the panic does not escape), and the panic value stays out of the
// logs and the answer.
func TestPanickingHandlerAnswersJSON500AndLogsOneLine(t *testing.T) {
	var logs bytes.Buffer
	h := requestLog(slog.New(slog.NewJSONHandler(&logs, nil)), http.HandlerFunc(func(http.ResponseWriter, *http.Request) {
		panic("boom with secret-value")
	}))
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "/api/v1/x?token=q", nil))
	if rec.Code != http.StatusInternalServerError || !strings.HasPrefix(rec.Header().Get("Content-Type"), "application/json") {
		t.Fatalf("answer = %d %q, want JSON 500", rec.Code, rec.Header().Get("Content-Type"))
	}
	var body map[string]string
	if err := json.Unmarshal(rec.Body.Bytes(), &body); err != nil {
		t.Fatalf("body is not JSON: %v: %s", err, rec.Body.String())
	}
	if body["error"] != "internal error" || body["request_id"] == "" || body["request_id"] != rec.Header().Get(requestIDHeader) {
		t.Errorf("body = %v, header id %q", body, rec.Header().Get(requestIDHeader))
	}
	if strings.Contains(rec.Body.String(), "secret-value") {
		t.Errorf("panic value reached the answer: %s", rec.Body.String())
	}
	if n := strings.Count(strings.TrimSpace(logs.String()), "\n") + 1; n != 1 {
		t.Fatalf("want one log line, got %d:\n%s", n, logs.String())
	}
	entry := lastLogLine(t, &logs)
	if entry["status"] != float64(http.StatusInternalServerError) {
		t.Errorf("status = %v, want 500", entry["status"])
	}
	if id, _ := entry["request_id"].(string); id == "" || id != body["request_id"] {
		t.Errorf("request_id %v does not match the answer %q", entry["request_id"], body["request_id"])
	}
	if strings.Contains(logs.String(), "secret-value") || strings.Contains(logs.String(), "token=") {
		t.Errorf("panic value or query reached the log: %s", logs.String())
	}
}

// Once the response has started there is no clean 500 to send: the panic is
// re-raised so net/http drops the connection, and the line is still logged.
func TestPanicAfterResponseStartedIsReRaised(t *testing.T) {
	var logs bytes.Buffer
	h := requestLog(slog.New(slog.NewJSONHandler(&logs, nil)), http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		w.WriteHeader(http.StatusOK)
		panic("late")
	}))
	func() {
		defer func() {
			if recover() == nil {
				t.Error("the panic was swallowed after the response started")
			}
		}()
		h.ServeHTTP(httptest.NewRecorder(), httptest.NewRequest(http.MethodGet, "/api/v1/x", nil))
	}()
	if entry := lastLogLine(t, &logs); entry["status"] != float64(http.StatusOK) {
		t.Errorf("status = %v, want the 200 already sent", entry["status"])
	}
}

// The server's own handler chain must write its request line to the logger the
// server was given, as JSON.
func TestServerHandlerWritesRequestLinesToItsLogger(t *testing.T) {
	var logs bytes.Buffer
	s := &Server{cfg: Config{BaseURL: "http://localhost:8080"}, mux: http.NewServeMux(), reqLog: newRequestLogger(&logs)}
	s.mux.HandleFunc("GET /ping", func(w http.ResponseWriter, _ *http.Request) { _, _ = io.WriteString(w, "pong") })
	rec := httptest.NewRecorder()
	s.Handler().ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "/ping?x=1", nil))
	entry := lastLogLine(t, &logs)
	if entry["path"] != "/ping" || entry["status"] != float64(http.StatusOK) || entry["request_id"] != rec.Header().Get(requestIDHeader) {
		t.Errorf("request line = %v", entry)
	}
}

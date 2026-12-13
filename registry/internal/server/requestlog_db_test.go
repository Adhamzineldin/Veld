package server_test

import (
	"io"
	"net/http"
	"os"
	"strings"
	"testing"

	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

// New must send the request log to stderr. This runs the real constructor and
// reads what it wrote there.
func TestNewWritesRequestLinesToStderr(t *testing.T) {
	e := servertest.Database(t)
	r, w, err := os.Pipe()
	if err != nil {
		t.Fatal(err)
	}
	saved := os.Stderr
	os.Stderr = w
	defer func() { os.Stderr = saved }()
	e.Start()
	resp, err := http.Get(e.URL + "/api/v1/stats")
	if err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	os.Stderr = saved
	_ = w.Close()
	out, err := io.ReadAll(r)
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(out), `"msg":"request"`) || !strings.Contains(string(out), `"path":"/api/v1/stats"`) {
		t.Errorf("no request line on stderr for New(): %s", out)
	}
}

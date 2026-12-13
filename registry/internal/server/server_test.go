package server

import (
	"context"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"
)

// A shutdown must let a request that is already running finish, and serve
// must not return before it has.
func TestServeDrainsOpenRequestsOnShutdown(t *testing.T) {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	started := make(chan struct{})
	slow := http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		close(started)
		time.Sleep(400 * time.Millisecond)
		_, _ = io.WriteString(w, "done")
	})
	ctx, cancel := context.WithCancel(context.Background())
	returned := make(chan time.Time, 1)
	go func() {
		if err := serve(ctx, ln, slow, 5*time.Second); err != nil {
			t.Errorf("serve: %v", err)
		}
		returned <- time.Now()
	}()

	body := make(chan string, 1)
	go func() {
		resp, err := http.Get("http://" + ln.Addr().String() + "/")
		if err != nil {
			body <- "error: " + err.Error()
			return
		}
		defer resp.Body.Close()
		b, _ := io.ReadAll(resp.Body)
		body <- string(b)
	}()
	<-started
	cancel() // the shutdown signal arrives while the request is running

	got := <-body
	finished := time.Now()
	if got != "done" {
		t.Fatalf("open request was cut off: %q", got)
	}
	if ret := <-returned; ret.Before(finished.Add(-50 * time.Millisecond)) {
		t.Fatal("serve returned before the open request finished")
	}
}

// A listener that fails is reported, not swallowed.
func TestServeReportsAListenerFailure(t *testing.T) {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	ln.Close()
	if err := serve(context.Background(), ln, http.NotFoundHandler(), time.Second); err == nil {
		t.Fatal("serve on a closed listener returned nil")
	}
}

func TestWithLimitsCapsTheBody(t *testing.T) {
	read := http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if _, err := io.ReadAll(r.Body); err != nil {
			http.Error(w, "too large", http.StatusRequestEntityTooLarge)
			return
		}
		_, _ = io.WriteString(w, "ok")
	})
	big := strings.Repeat("x", 100<<10)
	cases := []struct {
		name string
		lim  requestLimits
		body string
		want int
	}{
		{"json route, small body", jsonLimits, `{"a":1}`, http.StatusOK},
		{"json route, 100 KB body", jsonLimits, big, http.StatusRequestEntityTooLarge},
		{"publish route leaves the cap to the handler", publishLimits, big, http.StatusOK},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			rec := httptest.NewRecorder()
			req := httptest.NewRequest(http.MethodPost, "/", strings.NewReader(c.body))
			withLimits(c.lim, read).ServeHTTP(rec, req)
			if rec.Code != c.want {
				t.Fatalf("status %d, want %d", rec.Code, c.want)
			}
		})
	}
}

func TestLimitsFor(t *testing.T) {
	if limitsFor("POST /api/v1/packages") != publishLimits {
		t.Fatal("publish does not get the publish limits")
	}
	if limitsFor("GET /api/v1/packages/{org}/{name}/{version}/download") != downloadLimits {
		t.Fatal("download does not get the download limits")
	}
	for _, p := range []string{"POST /api/v1/auth/register", "POST /api/v1/tokens", "POST /api/v1/orgs"} {
		if limitsFor(p) != jsonLimits {
			t.Fatalf("%s does not get the JSON limits", p)
		}
	}
}

// A short secret is refused with a message that names the real settings.
func TestNewNamesTheSecretSettingsOnAShortSecret(t *testing.T) {
	_, err := New(Config{JWTSecret: "short"})
	if err == nil {
		t.Fatal("accepted a short secret")
	}
	for _, want := range []string{"--secret", "VELD_SECRET", `"secret"`} {
		if !strings.Contains(err.Error(), want) {
			t.Fatalf("message %q does not name %s", err, want)
		}
	}
	if strings.Contains(err.Error(), "JWT_SECRET") {
		t.Fatalf("message still names JWT_SECRET: %q", err)
	}
}

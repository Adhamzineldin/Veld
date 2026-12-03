package server

import (
	"context"
	"io"
	"net"
	"net/http"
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

package main

import (
	"bytes"
	"net"
	"net/http"
	"net/http/httptest"
	"testing"
)

func TestProbeURL(t *testing.T) {
	cases := map[string]string{
		":8080":          "http://127.0.0.1:8080/readyz",
		"0.0.0.0:9090":   "http://127.0.0.1:9090/readyz",
		"[::]:9090":      "http://127.0.0.1:9090/readyz",
		"10.0.0.5:8080":  "http://10.0.0.5:8080/readyz",
		"[::1]:8080":     "http://[::1]:8080/readyz",
		"localhost:8081": "http://localhost:8081/readyz",
	}
	for addr, want := range cases {
		if got := probeURL(addr); got != want {
			t.Errorf("probeURL(%q) = %q, want %q", addr, got, want)
		}
	}
}

// serveReady starts a server on a free loopback port answering code on /readyz.
func serveReady(t *testing.T, code int) string {
	t.Helper()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	srv := httptest.NewUnstartedServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/readyz" {
			http.NotFound(w, r)
			return
		}
		w.WriteHeader(code)
	}))
	srv.Listener = ln
	srv.Start()
	t.Cleanup(srv.Close)
	return ln.Addr().String()
}

// The probe follows the --addr flag, which the old wget probe ignored.
func TestHealthcheckFollowsTheAddrFlag(t *testing.T) {
	t.Setenv("VELD_ADDR", ":1") // wrong on purpose: the flag must win
	addr := serveReady(t, http.StatusOK)
	var out, errb bytes.Buffer
	if err := runHealthcheck([]string{"--addr", addr}, &out, &errb); err != nil {
		t.Fatalf("healthy server reported unhealthy: %v", err)
	}
}

func TestHealthcheckReadsVeldAddrForASpecificInterface(t *testing.T) {
	t.Setenv("VELD_ADDR", serveReady(t, http.StatusOK))
	if err := runHealthcheck(nil, &bytes.Buffer{}, &bytes.Buffer{}); err != nil {
		t.Fatalf("probe of the bound interface failed: %v", err)
	}
}

func TestHealthcheckFailsWhenNotReady(t *testing.T) {
	addr := serveReady(t, http.StatusServiceUnavailable)
	if err := runHealthcheck([]string{"--addr", addr}, &bytes.Buffer{}, &bytes.Buffer{}); err == nil {
		t.Fatal("a 503 was reported as healthy")
	}
}

func TestHealthcheckFailsWhenNothingListens(t *testing.T) {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	addr := ln.Addr().String()
	ln.Close()
	if err := runHealthcheck([]string{"--addr", addr}, &bytes.Buffer{}, &bytes.Buffer{}); err == nil {
		t.Fatal("a closed port was reported as healthy")
	}
}

package clientip

import (
	"net/http"
	"net/http/httptest"
	"testing"
)

func request(remote string, xff ...string) *http.Request {
	r := httptest.NewRequest(http.MethodGet, "/", nil)
	r.RemoteAddr = remote
	for _, v := range xff {
		r.Header.Add("X-Forwarded-For", v)
	}
	return r
}

func TestClientIgnoresForwardedForWithoutTrustedProxies(t *testing.T) {
	r, err := New(nil)
	if err != nil {
		t.Fatal(err)
	}
	got := r.Client(request("203.0.113.9:4444", "198.51.100.7"))
	if got != "203.0.113.9" {
		t.Fatalf("Client = %q, want the peer 203.0.113.9", got)
	}
}

func TestClientReadsForwardedForFromTrustedProxy(t *testing.T) {
	r, err := New([]string{"10.0.0.0/8"})
	if err != nil {
		t.Fatal(err)
	}
	cases := []struct {
		name string
		xff  []string
		want string
	}{
		{"single entry", []string{"198.51.100.7"}, "198.51.100.7"},
		{"right-most untrusted wins over a forged left entry", []string{"6.6.6.6, 198.51.100.7"}, "198.51.100.7"},
		{"trusted hops on the right are skipped", []string{"198.51.100.7, 10.1.1.1"}, "198.51.100.7"},
		{"no header falls back to the peer", nil, "10.0.0.5"},
		{"malformed right-most entry falls back to the peer", []string{"198.51.100.7, not-an-ip"}, "10.0.0.5"},
		{"malformed entry further left is never reached", []string{"not-an-ip, 198.51.100.7"}, "198.51.100.7"},
		{"several header lines are joined", []string{"198.51.100.7", "10.2.2.2"}, "198.51.100.7"},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			if got := r.Client(request("10.0.0.5:80", c.xff...)); got != c.want {
				t.Fatalf("Client = %q, want %q", got, c.want)
			}
		})
	}
}

func TestClientHandlesBareAndIPv6Peers(t *testing.T) {
	r, err := New([]string{"2001:db8::1"})
	if err != nil {
		t.Fatal(err)
	}
	if got := r.Client(request("[2001:db8::1]:443", "198.51.100.7")); got != "198.51.100.7" {
		t.Fatalf("IPv6 trusted peer: Client = %q", got)
	}
	if got := r.Client(request("192.0.2.8")); got != "192.0.2.8" {
		t.Fatalf("bare peer address: Client = %q", got)
	}
}

func TestNewRejectsAnInvalidEntry(t *testing.T) {
	if _, err := New([]string{"10.0.0.0/99"}); err == nil {
		t.Fatal("invalid CIDR accepted")
	}
	if _, err := New([]string{"  "}); err != nil {
		t.Fatalf("blank entry rejected: %v", err)
	}
}

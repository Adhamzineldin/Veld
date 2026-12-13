// Package clientip works out the address a request really came from. Behind
// a reverse proxy the peer is the proxy, so the client is read from
// X-Forwarded-For, but only when the peer is a proxy the operator trusts.
package clientip

import (
	"fmt"
	"net"
	"net/http"
	"net/netip"
	"strings"
)

// Resolver holds the trusted proxy ranges. The zero value trusts none.
type Resolver struct {
	trusted []netip.Prefix
}

// New builds a Resolver from entries that are single addresses or CIDR
// ranges, for example "10.0.0.5" or "172.16.0.0/12". Blank entries are skipped.
func New(entries []string) (*Resolver, error) {
	var r Resolver
	for _, e := range entries {
		e = strings.TrimSpace(e)
		if e == "" {
			continue
		}
		p, err := parsePrefix(e)
		if err != nil {
			return nil, fmt.Errorf("trusted proxy %q: %w", e, err)
		}
		r.trusted = append(r.trusted, p)
	}
	return &r, nil
}

func parsePrefix(e string) (netip.Prefix, error) {
	if strings.Contains(e, "/") {
		return netip.ParsePrefix(e)
	}
	addr, err := netip.ParseAddr(e)
	if err != nil {
		return netip.Prefix{}, err
	}
	return netip.PrefixFrom(addr, addr.BitLen()), nil
}

func (r *Resolver) isTrusted(a netip.Addr) bool {
	a = a.Unmap()
	for _, p := range r.trusted {
		if p.Contains(a) {
			return true
		}
	}
	return false
}

// Client returns the address the request came from. When the peer is not a
// trusted proxy, that peer is the client and X-Forwarded-For is ignored. When
// it is, the right-most X-Forwarded-For entry that is not itself a trusted
// proxy is the client. Anything unreadable yields the peer address.
func (r *Resolver) Client(req *http.Request) string {
	peer := peerAddr(req.RemoteAddr)
	if !peer.IsValid() || !r.isTrusted(peer) {
		return addrString(peer, req.RemoteAddr)
	}
	entries := splitForwarded(req.Header.Values("X-Forwarded-For"))
	for i := len(entries) - 1; i >= 0; i-- {
		hop, err := netip.ParseAddr(entries[i])
		if err != nil {
			break
		}
		if !r.isTrusted(hop) {
			return hop.Unmap().String()
		}
	}
	return peer.Unmap().String()
}

// peerAddr parses host:port (or a bare address) from RemoteAddr.
func peerAddr(remote string) netip.Addr {
	if ap, err := netip.ParseAddrPort(remote); err == nil {
		return ap.Addr()
	}
	host, _, err := net.SplitHostPort(remote)
	if err != nil {
		host = remote
	}
	a, err := netip.ParseAddr(host)
	if err != nil {
		return netip.Addr{}
	}
	return a
}

func addrString(a netip.Addr, raw string) string {
	if a.IsValid() {
		return a.Unmap().String()
	}
	return raw
}

func splitForwarded(values []string) []string {
	var out []string
	for _, v := range values {
		for _, part := range strings.Split(v, ",") {
			if p := strings.TrimSpace(part); p != "" {
				out = append(out, p)
			}
		}
	}
	return out
}

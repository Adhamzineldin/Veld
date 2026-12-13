package handlers

import (
	"net"
	"net/http"
)

// clientIP is the address a request came from, without the port. It is the
// connection's peer address; forwarded headers are not trusted here, so an
// audit row never records a client-supplied address.
func clientIP(r *http.Request) string {
	host, _, err := net.SplitHostPort(r.RemoteAddr)
	if err != nil {
		return r.RemoteAddr
	}
	return host
}

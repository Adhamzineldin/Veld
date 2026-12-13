package main

import (
	"context"
	"fmt"
	"io"
	"net"
	"net/http"
	"strings"
	"time"
)

// healthTimeout bounds the probe, so a hung server reports unhealthy.
const healthTimeout = 4 * time.Second

// runHealthcheck is the container probe: it resolves the listen address the
// same way serve does (flag, VELD_ADDR, config file, default) and asks /readyz.
// A nil result means the registry is ready.
func runHealthcheck(args []string, stdout, stderr io.Writer) error {
	var s settings
	fs := newFlags("veld-registry healthcheck", stderr)
	s.bindCore(fs)
	if err := parseFlags(fs, args); err != nil {
		return err
	}
	fc, err := loadFile(s.configPath())
	if err != nil {
		return err
	}
	cfg := s.resolveCore(fc)
	url := probeURL(cfg.Addr)
	ctx, cancel := context.WithTimeout(context.Background(), healthTimeout)
	defer cancel()
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, url, nil)
	if err != nil {
		return fmt.Errorf("healthcheck: %w", err)
	}
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		return fmt.Errorf("healthcheck: %w", err)
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return fmt.Errorf("healthcheck: %s answered %s", url, resp.Status)
	}
	fmt.Fprintln(stdout, "ready")
	return nil
}

// probeURL is the /readyz URL for a listen address. An empty or wildcard host
// means every interface, which the loopback address reaches.
func probeURL(addr string) string {
	host, port, err := net.SplitHostPort(addr)
	if err != nil {
		host, port = "", strings.TrimPrefix(addr, ":")
	}
	if host == "" || host == "0.0.0.0" || host == "::" {
		host = "127.0.0.1"
	}
	return "http://" + net.JoinHostPort(host, port) + "/readyz"
}

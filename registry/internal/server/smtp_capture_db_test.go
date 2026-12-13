package server_test

import (
	"bufio"
	"io"
	"net"
	"strings"
	"sync"
	"testing"
	"time"
)

// capturedMail is one message the fake SMTP server accepted.
type capturedMail struct {
	To, Subject, Body string
}

// mailbox is a fake SMTP server that accepts every message and keeps it.
type mailbox struct {
	Host string
	Port int
	mu   sync.Mutex
	got  []capturedMail
}

// startCapturingSMTP runs the fake server until the test ends.
func startCapturingSMTP(t *testing.T) *mailbox {
	t.Helper()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { ln.Close() })
	addr := ln.Addr().(*net.TCPAddr)
	m := &mailbox{Host: addr.IP.String(), Port: addr.Port}
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			go m.serve(c)
		}
	}()
	return m
}

func (m *mailbox) serve(c net.Conn) {
	defer c.Close()
	r := bufio.NewReader(c)
	reply := func(line string) { _, _ = io.WriteString(c, line+"\r\n") }
	reply("220 capture.test ESMTP")
	var to string
	for {
		line, err := r.ReadString('\n')
		if err != nil {
			return
		}
		cmd := strings.ToUpper(strings.TrimSpace(line))
		switch {
		case strings.HasPrefix(cmd, "EHLO"), strings.HasPrefix(cmd, "HELO"):
			reply("250 capture.test")
		case strings.HasPrefix(cmd, "MAIL FROM"):
			reply("250 ok")
		case strings.HasPrefix(cmd, "RCPT TO"):
			to = strings.Trim(line[strings.Index(line, "<"):], "<>\r\n ")
			reply("250 ok")
		case strings.HasPrefix(cmd, "DATA"):
			reply("354 go ahead")
			m.record(to, readData(r))
			reply("250 queued")
		case strings.HasPrefix(cmd, "QUIT"):
			reply("221 bye")
			return
		default:
			reply("250 ok")
		}
	}
}

// readData reads a message up to the line that holds a single dot.
func readData(r *bufio.Reader) string {
	var b strings.Builder
	for {
		line, err := r.ReadString('\n')
		if err != nil || line == ".\r\n" {
			return b.String()
		}
		b.WriteString(line)
	}
}

func (m *mailbox) record(to, data string) {
	subject := ""
	for _, l := range strings.Split(data, "\r\n") {
		if s, ok := strings.CutPrefix(l, "Subject: "); ok {
			subject = s
		}
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	m.got = append(m.got, capturedMail{To: to, Subject: subject, Body: data})
}

// with returns the captured messages whose subject contains text.
func (m *mailbox) with(text string) []capturedMail {
	m.mu.Lock()
	defer m.mu.Unlock()
	var out []capturedMail
	for _, c := range m.got {
		if strings.Contains(c.Subject, text) {
			out = append(out, c)
		}
	}
	return out
}

// waitFor waits until n messages with text in the subject have arrived.
func (m *mailbox) waitFor(t *testing.T, text string, n int) []capturedMail {
	t.Helper()
	deadline := time.Now().Add(10 * time.Second)
	for time.Now().Before(deadline) {
		if got := m.with(text); len(got) >= n {
			return got
		}
		time.Sleep(25 * time.Millisecond)
	}
	t.Fatalf("waited for %d mails with %q in the subject, got %d", n, text, len(m.with(text)))
	return nil
}

// settle gives mail that must NOT arrive a moment to show up.
func settle() { time.Sleep(600 * time.Millisecond) }

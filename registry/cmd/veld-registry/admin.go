package main

import (
	"bufio"
	"errors"
	"fmt"
	"io"
	"strings"

	"github.com/Adhamzineldin/Veld/registry/internal/server"
)

const adminUsage = "usage: veld-registry admin create-user --email ADDRESS --username NAME < password-file, or: veld-registry admin orphan-blobs [--min-age 1h] [--delete], or: veld-registry admin seed-demo --yes-load-demo-data"

// runAdmin dispatches the operator subcommands.
func runAdmin(args []string, stdin io.Reader, stdout, stderr io.Writer) error {
	if len(args) == 0 {
		return errors.New(adminUsage)
	}
	switch args[0] {
	case "create-user":
		return createUser(args[1:], stdin, stdout, stderr)
	case "orphan-blobs":
		return orphanBlobs(args[1:], stdout, stderr)
	case "seed-demo":
		return seedDemo(args[1:], stdout, stderr)
	default:
		return errors.New(adminUsage)
	}
}

// createUser makes an account without the HTTP API, so it works when
// registration is closed. The password is read from stdin, never from argv,
// where other users of the machine could read it in the process list.
func createUser(args []string, stdin io.Reader, stdout, stderr io.Writer) error {
	var s settings
	var email, username string
	fs := newFlags("veld-registry admin create-user", stderr)
	s.bindCore(fs)
	fs.StringVar(&email, "email", "", "email address of the new account")
	fs.StringVar(&username, "username", "", "username of the new account")
	if err := parseFlags(fs, args); err != nil {
		return err
	}
	if email == "" || username == "" {
		return errors.New("--email and --username are required; " + adminUsage)
	}
	cfg, err := s.resolveStore()
	if err != nil {
		return err
	}
	if cfg.DSN == "" {
		return errors.New("database DSN is required (--dsn, VELD_DSN or \"dsn\" in registry.config.json)")
	}
	password, err := readPassword(stdin)
	if err != nil {
		return err
	}
	user, err := server.CreateAccount(cfg.DSN, email, username, password)
	if err != nil {
		return err
	}
	fmt.Fprintf(stdout, "created user %s\n", user.Username)
	return nil
}

// readPassword reads the first line of stdin and strips only its line ending,
// so a password's own spaces are kept.
func readPassword(stdin io.Reader) (string, error) {
	line, err := bufio.NewReader(stdin).ReadString('\n')
	if err != nil && !errors.Is(err, io.EOF) {
		return "", fmt.Errorf("read password from stdin: %w", err)
	}
	password := strings.TrimSuffix(strings.TrimSuffix(line, "\n"), "\r")
	if password == "" {
		return "", errors.New("no password on stdin (pipe it in: printf '%s' \"$PASSWORD\" | ...)")
	}
	return password, nil
}

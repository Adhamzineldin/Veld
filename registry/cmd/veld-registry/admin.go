package main

import (
	"bufio"
	"errors"
	"fmt"
	"io"
	"strings"

	"github.com/Adhamzineldin/Veld/registry/internal/server"
)

const adminUsage = "usage: veld-registry admin create-user --email ADDRESS --username NAME < password-file"

// runAdmin dispatches the operator subcommands.
func runAdmin(args []string, stdin io.Reader, stdout, stderr io.Writer) error {
	if len(args) == 0 || args[0] != "create-user" {
		return errors.New(adminUsage)
	}
	return createUser(args[1:], stdin, stdout, stderr)
}

// createUser makes an account without the HTTP API, so it works when
// registration is closed. The password is read from stdin, never from argv,
// where other users of the machine could read it in the process list.
func createUser(args []string, stdin io.Reader, stdout, stderr io.Writer) error {
	var s settings
	var email, username string
	fs := newFlags("veld-registry admin create-user", stderr)
	s.bind(fs)
	fs.StringVar(&email, "email", "", "email address of the new account")
	fs.StringVar(&username, "username", "", "username of the new account")
	if err := parseFlags(fs, args); err != nil {
		return err
	}
	if email == "" || username == "" {
		return errors.New("--email and --username are required; " + adminUsage)
	}
	cfg, err := s.resolve()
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

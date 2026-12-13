package main

import (
	"flag"
	"fmt"
	"os"
	"strconv"
	"strings"

	"github.com/Adhamzineldin/Veld/registry/internal/server/handlers"
)

// flagsSet returns the names of the flags given on the command line.
func flagsSet() map[string]bool {
	set := map[string]bool{}
	flag.Visit(func(f *flag.Flag) { set[f.Name] = true })
	return set
}

// pickInt64 resolves one whole-number setting in the usual order: the flag
// when it was given, then the environment variable env, then the config
// file, then def. A value that is not a number is an error, never a default.
func pickInt64(flagSet bool, flagVal int64, env string, file *int64, def int64) (int64, error) {
	if flagSet {
		return flagVal, nil
	}
	if v := os.Getenv(env); v != "" {
		n, err := strconv.ParseInt(v, 10, 64)
		if err != nil {
			return 0, fmt.Errorf("%s must be a whole number: %w", env, err)
		}
		return n, nil
	}
	if file != nil {
		return *file, nil
	}
	return def, nil
}

// limitFlags are the package-limit flags as parsed. Unset flags are zero.
type limitFlags struct {
	upload, unpacked, files int64
}

// packageLimits resolves the upload limits. Zero means "use the default",
// which the server applies (handlers.DefaultLimits).
func packageLimits(set map[string]bool, f limitFlags, fc fileConfig) (handlers.Limits, error) {
	upload, err := pickInt64(set["max-upload-bytes"], f.upload, "MAX_UPLOAD_BYTES", fc.MaxUploadBytes, 0)
	if err != nil {
		return handlers.Limits{}, err
	}
	unpacked, err := pickInt64(set["max-unpacked-bytes"], f.unpacked, "MAX_UNPACKED_BYTES", fc.MaxUnpackedBytes, 0)
	if err != nil {
		return handlers.Limits{}, err
	}
	files, err := pickInt64(set["max-package-files"], f.files, "MAX_PACKAGE_FILES", fc.MaxPackageFiles, 0)
	if err != nil {
		return handlers.Limits{}, err
	}
	return handlers.Limits{UploadBytes: upload, UnpackedBytes: unpacked, Files: int(files)}, nil
}

// defineLimitFlags registers the package-limit flags. Call it before flag.Parse.
func defineLimitFlags() *limitFlags {
	var f limitFlags
	flag.Int64Var(&f.upload, "max-upload-bytes", 0, "largest package upload in bytes (default 5242880)")
	flag.Int64Var(&f.unpacked, "max-unpacked-bytes", 0, "largest unpacked package in bytes (default 20971520)")
	flag.Int64Var(&f.files, "max-package-files", 0, "most files in one package (default 1000)")
	return &f
}

// registrationFlags are the registration flags as parsed. Unset flags are empty.
type registrationFlags struct {
	mode, domains string
}

// defineRegistrationFlags registers the registration flags. Call it before flag.Parse.
func defineRegistrationFlags() *registrationFlags {
	var f registrationFlags
	flag.StringVar(&f.mode, "registration", "", "who may create an account: open, domain or closed (default closed)")
	flag.StringVar(&f.domains, "registration-domains", "", "comma-separated email domains for registration mode domain")
	return &f
}

// registrationSettings resolves the registration mode and domains: the flag,
// then REGISTRATION_MODE and REGISTRATION_DOMAINS, then the config file. An
// unset mode is closed; the server checks the combination when it starts.
func registrationSettings(set map[string]bool, f registrationFlags, fc fileConfig) (string, []string) {
	mode := f.mode
	if !set["registration"] {
		mode = first(os.Getenv("REGISTRATION_MODE"), fc.Registration)
	}
	if mode == "" {
		mode = "closed"
	}
	if set["registration-domains"] {
		return mode, splitList(f.domains)
	}
	if env := os.Getenv("REGISTRATION_DOMAINS"); env != "" {
		return mode, splitList(env)
	}
	return mode, fc.RegistrationDomains
}

// splitList splits a comma-separated list, dropping blanks.
func splitList(s string) []string {
	var out []string
	for _, part := range strings.Split(s, ",") {
		if p := strings.TrimSpace(part); p != "" {
			out = append(out, p)
		}
	}
	return out
}

// defaultOrgQuotaBytes is the storage quota of one organization: 1 GB.
const defaultOrgQuotaBytes = 1 << 30

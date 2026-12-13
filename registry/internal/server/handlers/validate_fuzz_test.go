package handlers

import (
	"archive/tar"
	"bytes"
	"compress/gzip"
	"fmt"
	"io"
	"strings"
	"testing"
)

// maxSeedBytes keeps the fuzz corpus small: the archives that exceed it are
// exercised by the table test instead.
const maxSeedBytes = 64 << 10

// largeArchives are the hostile archives too big to seed the fuzzer with.
var largeArchives = map[string]bool{"too many entries": true, "unpacks past the size limit": true}

// FuzzValidateTarball feeds arbitrary bytes to ValidatePackage, the registry's
// package validator, once as the archive itself and once as the tar stream
// inside a gzip wrapper, so the fuzzer reaches the tar parser on most inputs.
// Whatever is accepted must be a manifest-checked archive whose entries are
// all safe, regular, and unique.
func FuzzValidateTarball(f *testing.F) {
	seeds := [][]byte{entriesTar(f, goodEntries())}
	for _, c := range hostileArchives() {
		if largeArchives[c.name] {
			continue
		}
		if data := c.build(f); len(data) <= maxSeedBytes {
			seeds = append(seeds, data)
		}
	}
	for _, s := range seeds {
		f.Add(gzipData(s))
		f.Add(s)
	}
	f.Fuzz(func(t *testing.T, data []byte) {
		checkArchive(t, data)
		checkArchive(t, gzipData(data))
	})
}

func checkArchive(t *testing.T, data []byte) {
	t.Helper()
	m, err := ValidatePackage("acme", "lib", "1.0.0", bytes.NewReader(data), DefaultLimits())
	if err != nil {
		return
	}
	if m == nil {
		t.Fatal("accepted an archive without a manifest")
	}
	names, err := archiveEntries(data)
	if err != nil {
		t.Fatalf("accepted an archive that cannot be read again: %v", err)
	}
	seen := map[string]bool{}
	for _, n := range names {
		if err := checkEntryName(n); err != nil {
			t.Fatalf("accepted an unsafe entry: %v", err)
		}
		if seen[n] {
			t.Fatalf("accepted a duplicate entry %q", n)
		}
		seen[n] = true
	}
}

// archiveEntries lists the names of the entries in a gzip-compressed tar
// archive (directories without their trailing slash). It fails on any other entry type.
func archiveEntries(data []byte) ([]string, error) {
	gz, err := gzip.NewReader(bytes.NewReader(data))
	if err != nil {
		return nil, err
	}
	defer gz.Close()
	tr := tar.NewReader(gz)
	var names []string
	for {
		hdr, err := tr.Next()
		if err == io.EOF {
			return names, nil
		}
		if err != nil {
			return nil, err
		}
		if hdr.Typeflag != tar.TypeReg && hdr.Typeflag != tar.TypeDir {
			return nil, fmt.Errorf("entry %q has type %q", hdr.Name, hdr.Typeflag)
		}
		names = append(names, strings.TrimSuffix(hdr.Name, "/"))
	}
}

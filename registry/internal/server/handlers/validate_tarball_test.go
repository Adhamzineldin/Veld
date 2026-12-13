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

// gzipData compresses data. Writing to a buffer cannot fail.
func gzipData(data []byte) []byte {
	var buf bytes.Buffer
	gz := gzip.NewWriter(&buf)
	_, _ = gz.Write(data)
	_ = gz.Close()
	return buf.Bytes()
}

// zeros is an endless stream of zero bytes, for entries of a chosen size.
type zeros struct{}

func (zeros) Read(p []byte) (int, error) {
	clear(p)
	return len(p), nil
}

// hostileArchive is one archive that ValidatePackage must refuse. build returns
// the uncompressed tar bytes; the tests and the fuzz seeds compress them.
type hostileArchive struct {
	name  string
	build func(t testing.TB) []byte
}

func oneEntry(name string, typ byte) func(testing.TB) []byte {
	return func(t testing.TB) []byte {
		return entriesTar(t, append(goodEntries(), entry{name: name, body: "x", typ: typ}))
	}
}

func hostileArchives() []hostileArchive {
	return []hostileArchive{
		{"parent segment", oneEntry("contracts/../../escape.veld", tar.TypeReg)},
		{"leading parent segment", oneEntry("../escape.veld", tar.TypeReg)},
		{"absolute path", oneEntry("/etc/passwd", tar.TypeReg)},
		{"backslash separator", oneEntry(`contracts\a.veld`, tar.TypeReg)},
		{"drive letter", oneEntry("C:/escape.veld", tar.TypeReg)},
		{"unclean path", oneEntry("contracts//a.veld", tar.TypeReg)},
		{"dot prefix", oneEntry("./contracts/a.veld", tar.TypeReg)},
		{"directory with parent segment", oneEntry("../evil/", tar.TypeDir)},
		{"directory with absolute path", oneEntry("/abs/", tar.TypeDir)},
		{"directory with drive letter", oneEntry("C:/x/", tar.TypeDir)},
		{"directory with backslash", oneEntry(`contracts\dir\`, tar.TypeDir)},
		{"name longer than a path", oneEntry("contracts/"+strings.Repeat("a", maxEntryNameBytes), tar.TypeReg)},
		{"symlink", oneEntry("contracts/link.veld", tar.TypeSymlink)},
		{"hard link", oneEntry("contracts/link.veld", tar.TypeLink)},
		{"character device", oneEntry("contracts/dev.veld", tar.TypeChar)},
		{"block device", oneEntry("contracts/dev.veld", tar.TypeBlock)},
		{"fifo", oneEntry("contracts/pipe.veld", tar.TypeFifo)},
		{"manifest too large", func(t testing.TB) []byte {
			big := entry{name: manifestFileName, body: strings.Repeat("#", maxManifestBytes+1)}
			return entriesTar(t, []entry{big})
		}},
		{"too many entries", func(t testing.TB) []byte {
			var es []entry
			for i := 0; i <= maxEntries; i++ {
				es = append(es, entry{name: fmt.Sprintf("contracts/f%d.veld", i), body: "x"})
			}
			return entriesTar(t, es)
		}},
		{"header claims more than the archive holds", func(t testing.TB) []byte {
			var buf bytes.Buffer
			tw := tar.NewWriter(&buf)
			if err := tw.WriteHeader(&tar.Header{Name: "contracts/a.veld", Typeflag: tar.TypeReg, Mode: 0o644, Size: 1 << 33}); err != nil {
				t.Fatal(err)
			}
			return buf.Bytes() // the header only: no data and no end-of-archive
		}},
		{"unpacks past the size limit", func(t testing.TB) []byte {
			var buf bytes.Buffer
			tw := tar.NewWriter(&buf)
			if err := tw.WriteHeader(&tar.Header{Name: "contracts/a.veld", Typeflag: tar.TypeReg, Mode: 0o644, Size: maxUnpackedBytes + 1}); err != nil {
				t.Fatal(err)
			}
			if _, err := io.CopyN(tw, zeros{}, maxUnpackedBytes+1); err != nil {
				t.Fatal(err)
			}
			if err := tw.Close(); err != nil {
				t.Fatal(err)
			}
			return buf.Bytes()
		}},
		{"missing manifest", func(t testing.TB) []byte {
			return entriesTar(t, []entry{{name: "contracts/a.veld", body: "model A { id: string }\n"}})
		}},
	}
}

// Every hostile archive is refused, whether gzip-compressed or cut short.
func TestValidatePackageRefusesHostileArchives(t *testing.T) {
	for _, c := range hostileArchives() {
		t.Run(c.name, func(t *testing.T) {
			data := gzipData(c.build(t))
			if _, err := ValidatePackage("acme", "lib", "1.0.0", bytes.NewReader(data)); err == nil {
				t.Fatal("accepted a hostile archive")
			}
		})
	}
}

func TestValidatePackageRefusesBytesThatAreNotATarball(t *testing.T) {
	valid := gzipData(entriesTar(t, goodEntries()))
	cases := map[string][]byte{
		"plain text":       []byte("not gzip at all"),
		"gzip of non-tar":  gzipData([]byte("hello, this is not a tar archive")),
		"truncated gzip":   valid[:len(valid)/2],
		"empty input":      {},
		"gzip of zero tar": gzipData(nil),
	}
	for name, data := range cases {
		t.Run(name, func(t *testing.T) {
			if _, err := ValidatePackage("acme", "lib", "1.0.0", bytes.NewReader(data)); err == nil {
				t.Fatal("accepted bytes that are not a package")
			}
		})
	}
}

// A tarball that lists one name twice is refused: the digest checked for the
// name could belong to a copy an extractor does not keep.
func TestValidatePackageRejectsDuplicateNames(t *testing.T) {
	base := goodEntries()
	cases := map[string][]entry{
		"contract twice": append(append([]entry{}, base...),
			entry{name: "contracts/a.veld", body: "model B { id: int }\n"}),
		"manifest twice": append(append([]entry{}, base...),
			entry{name: manifestFileName, body: "name = \"@acme/lib\"\n"}),
	}
	for name, entries := range cases {
		t.Run(name, func(t *testing.T) {
			if _, err := ValidatePackage("acme", "lib", "1.0.0", bytes.NewReader(makeTarball(t, entries))); err == nil {
				t.Fatal("accepted a tarball that lists a name twice")
			}
		})
	}
}

// checkEntryName is the path rule for every regular entry. The table runs it on
// names directly, because the tar writer will not encode some of them (a NUL
// byte) and the reader would cut them short anyway.
func TestCheckEntryNameRefusesUnsafeNames(t *testing.T) {
	unsafe := []string{
		"", "/abs.veld", "contracts/../x.veld", "../x.veld", "contracts/./a.veld",
		"contracts//a.veld", "contracts/a.veld/", `contracts\a.veld`, "C:/x.veld",
		"contracts/a\x00.veld", "contracts/..", "..",
	}
	for _, n := range unsafe {
		if err := checkEntryName(n); err == nil {
			t.Errorf("checkEntryName(%q) accepted an unsafe name", n)
		}
	}
	for _, n := range []string{"contracts/a.veld", "veld-package.toml", "contracts/sub/b.veld"} {
		if err := checkEntryName(n); err != nil {
			t.Errorf("checkEntryName(%q) refused a safe name: %v", n, err)
		}
	}
}

// Directory entries are not extracted, but a clean contracts/ directory is still
// accepted, as the Rust client's packer lays out its archives.
func TestValidatePackageAcceptsDirectoryEntries(t *testing.T) {
	entries := append([]entry{{name: "contracts/", typ: tar.TypeDir}}, goodEntries()...)
	if _, err := ValidatePackage("acme", "lib", "1.0.0", bytes.NewReader(gzipData(entriesTar(t, entries)))); err != nil {
		t.Fatalf("refused a clean directory entry: %v", err)
	}
}

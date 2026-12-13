package handlers

import (
	"archive/tar"
	"bytes"
	"compress/gzip"
	"fmt"
	"io"
	"strconv"
	"strings"
	"testing"
	"time"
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
			for i := 0; i <= DefaultLimits().Files; i++ {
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
			if err := tw.WriteHeader(&tar.Header{Name: "contracts/a.veld", Typeflag: tar.TypeReg, Mode: 0o644, Size: DefaultLimits().UnpackedBytes + 1}); err != nil {
				t.Fatal(err)
			}
			if _, err := io.CopyN(tw, zeros{}, DefaultLimits().UnpackedBytes+1); err != nil {
				t.Fatal(err)
			}
			if err := tw.Close(); err != nil {
				t.Fatal(err)
			}
			return buf.Bytes()
		}},
		{"huge PAX path record", func(t testing.TB) []byte {
			return paxArchive(t, "path", "contracts/"+strings.Repeat("a", 4<<20)+".veld")
		}},
		{"huge GNU long name", func(t testing.TB) []byte {
			hdr := &tar.Header{Name: "contracts/" + strings.Repeat("a", 4<<20) + ".veld", Typeflag: tar.TypeReg, Mode: 0o644, Size: 1, Format: tar.FormatGNU}
			return tarWithHeader(t, hdr, "x")
		}},
		{"huge PAX extended record", func(t testing.TB) []byte {
			return paxArchive(t, "comment", strings.Repeat("c", 4<<20))
		}},
		{"missing manifest", func(t testing.TB) []byte {
			return entriesTar(t, []entry{{name: "contracts/a.veld", body: "model A { id: string }\n"}})
		}},
	}
}

// paxArchive is an archive whose first header is a PAX extended header with one
// record of the given key and value, followed by a plain file entry. The Go
// writer refuses records this large, so the record is written by hand.
func paxArchive(t testing.TB, key, value string) []byte {
	t.Helper()
	body := " " + key + "=" + value + "\n"
	n := len(body) + 1
	for len(strconv.Itoa(n)+body) != n {
		n++
	}
	rec := strconv.Itoa(n) + body
	var buf bytes.Buffer
	tw := tar.NewWriter(&buf)
	if err := tw.WriteHeader(&tar.Header{Typeflag: tar.TypeReg, Name: "PaxHeaders/entry", Size: int64(len(rec))}); err != nil {
		t.Fatal(err)
	}
	if _, err := io.WriteString(tw, rec); err != nil {
		t.Fatal(err)
	}
	if err := tw.WriteHeader(&tar.Header{Typeflag: tar.TypeReg, Name: "contracts/a.veld", Mode: 0o644, Size: 1}); err != nil {
		t.Fatal(err)
	}
	if _, err := io.WriteString(tw, "x"); err != nil {
		t.Fatal(err)
	}
	if err := tw.Close(); err != nil {
		t.Fatal(err)
	}
	// The Go writer refuses to encode 'x' headers, so the type byte is set after
	// the first header is written and its checksum is recomputed.
	b := buf.Bytes()
	b[156] = tar.TypeXHeader
	copy(b[148:156], "        ")
	sum := 0
	for _, c := range b[:512] {
		sum += int(c)
	}
	copy(b[148:156], fmt.Sprintf("%06o\x00 ", sum))
	return b
}

// tarWithHeader is an archive of one entry with the given header and body.
func tarWithHeader(t testing.TB, hdr *tar.Header, body string) []byte {
	t.Helper()
	var buf bytes.Buffer
	tw := tar.NewWriter(&buf)
	if err := tw.WriteHeader(hdr); err != nil {
		t.Fatal(err)
	}
	if _, err := io.WriteString(tw, body); err != nil {
		t.Fatal(err)
	}
	if err := tw.Close(); err != nil {
		t.Fatal(err)
	}
	return buf.Bytes()
}

// Every hostile archive is refused, whether gzip-compressed or cut short.
func TestValidatePackageRefusesHostileArchives(t *testing.T) {
	for _, c := range hostileArchives() {
		t.Run(c.name, func(t *testing.T) {
			data := gzipData(c.build(t))
			if _, err := ValidatePackage("acme", "lib", "1.0.0", bytes.NewReader(data), DefaultLimits()); err == nil {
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
			if _, err := ValidatePackage("acme", "lib", "1.0.0", bytes.NewReader(data), DefaultLimits()); err == nil {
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
			if _, err := ValidatePackage("acme", "lib", "1.0.0", bytes.NewReader(makeTarball(t, entries)), DefaultLimits()); err == nil {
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
	if _, err := ValidatePackage("acme", "lib", "1.0.0", bytes.NewReader(gzipData(entriesTar(t, entries))), DefaultLimits()); err != nil {
		t.Fatalf("refused a clean directory entry: %v", err)
	}
}

// paxRecord encodes one PAX record, whose length prefix counts itself.
func paxRecord(key, value string) string {
	body := " " + key + "=" + value + "\n"
	n := len(body) + 1
	for len(strconv.Itoa(n)+body) != n {
		n++
	}
	return strconv.Itoa(n) + body
}

// sparseArchive is a PAX 1.0 sparse entry: the archive is tiny, but the
// reader reports realsize bytes of zeros for the entry. The Go writer refuses
// GNU.sparse records, so the extended header is written by hand. The archive
// also carries a valid manifest, so only the sparse entry can make it fail.
func sparseArchive(t testing.TB, realsize int64) []byte {
	t.Helper()
	rec := paxRecord("GNU.sparse.major", "1") + paxRecord("GNU.sparse.minor", "0") +
		paxRecord("GNU.sparse.name", "contracts/b.veld") +
		paxRecord("GNU.sparse.realsize", strconv.FormatInt(realsize, 10))
	var buf bytes.Buffer
	tw := tar.NewWriter(&buf)
	if err := tw.WriteHeader(&tar.Header{Typeflag: tar.TypeReg, Name: "PaxHeaders/entry", Size: int64(len(rec))}); err != nil {
		t.Fatal(err)
	}
	if _, err := io.WriteString(tw, rec); err != nil {
		t.Fatal(err)
	}
	if err := tw.WriteHeader(&tar.Header{Typeflag: tar.TypeReg, Name: "contracts/b.veld", Mode: 0o644, Size: 512}); err != nil {
		t.Fatal(err)
	}
	block := make([]byte, 512)
	copy(block, "0\n") // an empty sparse map: the whole entry is a hole
	if _, err := tw.Write(block); err != nil {
		t.Fatal(err)
	}
	if err := tw.Close(); err != nil {
		t.Fatal(err)
	}
	b := buf.Bytes()
	b[156] = tar.TypeXHeader
	copy(b[148:156], "        ")
	sum := 0
	for _, c := range b[:512] {
		sum += int(c)
	}
	copy(b[148:156], fmt.Sprintf("%06o\x00 ", sum))
	return b
}

// withSparse is a valid package archive followed by the sparse entry.
func withSparse(t testing.TB, realsize int64) []byte {
	good := entriesTar(t, goodEntries())
	// drop the 1024-byte end-of-archive marker, append the sparse entry
	return append(good[:len(good)-1024:len(good)-1024], sparseArchive(t, realsize)...)
}

// A sparse entry would expand past the unpacked limit while being hashed. It
// is refused before a single byte of the hole is read.
func TestValidatePackageRefusesSparseEntries(t *testing.T) {
	for _, size := range []int64{DefaultLimits().UnpackedBytes + 1, 1 << 40, 1<<63 - 1} {
		data := gzipData(withSparse(t, size))
		start := time.Now()
		_, err := ValidatePackage("acme", "lib", "1.0.0", bytes.NewReader(data), DefaultLimits())
		if err == nil {
			t.Fatalf("accepted a sparse entry of %d bytes", size)
		}
		if d := time.Since(start); d > 2*time.Second {
			t.Fatalf("refusing a sparse entry of %d bytes took %v", size, d)
		}
	}
}

// A sparse entry within the limit is refused too: the archive is not what the
// manifest checksums describe, and the Rust packer never writes one.
func TestValidatePackageRefusesSmallSparseEntry(t *testing.T) {
	data := gzipData(withSparse(t, 100))
	if _, err := ValidatePackage("acme", "lib", "1.0.0", bytes.NewReader(data), DefaultLimits()); err == nil {
		t.Fatal("accepted a sparse entry")
	}
}

// The file limit counts regular files. Directory entries have their own cap and
// do not eat into it.
func TestValidatePackageCountsOnlyRegularFilesAgainstTheFileLimit(t *testing.T) {
	lim := DefaultLimits()
	lim.Files = 2
	dirs := []entry{{name: "contracts/", typ: tar.TypeDir}, {name: "contracts/x/", typ: tar.TypeDir}}
	ok := append(dirs, goodEntries()...) // two files, two directories
	if _, err := ValidatePackage("acme", "lib", "1.0.0", bytes.NewReader(gzipData(entriesTar(t, ok))), lim); err != nil {
		t.Fatalf("directories were counted as files: %v", err)
	}
	tooMany := append(goodEntries(), entry{name: "contracts/c.veld", body: "x"})
	if _, err := ValidatePackage("acme", "lib", "1.0.0", bytes.NewReader(gzipData(entriesTar(t, tooMany))), lim); err == nil {
		t.Fatal("accepted more regular files than the limit")
	}
	manyDirs := []entry{{name: "d1/", typ: tar.TypeDir}, {name: "d2/", typ: tar.TypeDir}, {name: "d3/", typ: tar.TypeDir}}
	if _, err := ValidatePackage("acme", "lib", "1.0.0", bytes.NewReader(gzipData(entriesTar(t, append(manyDirs, goodEntries()...)))), lim); err == nil {
		t.Fatal("accepted an unbounded number of directory entries")
	}
}

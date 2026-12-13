package handlers

import (
	"bytes"
	"testing"
)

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

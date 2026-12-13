package server

import (
	"archive/tar"
	"bytes"
	"compress/gzip"
	"crypto/sha256"
	"encoding/hex"
	"fmt"
)

// demoTarball builds a minimal valid package: veld-package.toml (plus extra
// tables such as [service] or [dependencies]) and one contract.
func demoTarball(org, name, version, extra string) ([]byte, error) {
	contract := fmt.Sprintf("model %s { id: string }\n", demoModelName(name))
	sum := sha256.Sum256([]byte(contract))
	manifest := fmt.Sprintf("name = \"@%s/%s\"\nversion = %q\nlanguage = \"2\"\ndescription = \"demo package\"\n\n[files]\n\"contracts/a.veld\" = \"%s\"\n",
		org, name, version, hex.EncodeToString(sum[:])) + extra
	var buf bytes.Buffer
	gz := gzip.NewWriter(&buf)
	tw := tar.NewWriter(gz)
	for _, f := range []struct{ name, body string }{
		{"veld-package.toml", manifest}, {"contracts/a.veld", contract},
	} {
		hdr := &tar.Header{Name: f.name, Typeflag: tar.TypeReg, Mode: 0o644, Size: int64(len(f.body))}
		if err := tw.WriteHeader(hdr); err != nil {
			return nil, err
		}
		if _, err := tw.Write([]byte(f.body)); err != nil {
			return nil, err
		}
	}
	if err := tw.Close(); err != nil {
		return nil, err
	}
	if err := gz.Close(); err != nil {
		return nil, err
	}
	return buf.Bytes(), nil
}

// demoModelName makes a model identifier from a package name.
func demoModelName(name string) string {
	out := []byte("M")
	for _, r := range []byte(name) {
		if (r >= 'a' && r <= 'z') || (r >= 'A' && r <= 'Z') || (r >= '0' && r <= '9') {
			out = append(out, r)
		}
	}
	return string(out)
}

// demoPackage is one version the demo publishes.
type demoPackage struct {
	org, name, version, extra string
}

const (
	platform = "demo-platform"
	partner  = "demo-partner"
	common   = "common-types"
	orders   = "orders-service"
	payments = "payments-service"
	storefr  = "storefront-service"
)

func dependsOn(dep, rng string) string {
	return fmt.Sprintf("\n[dependencies]\n\"%s\" = \"%s\"\n", dep, rng)
}

func service(consumes, dep string) string {
	svc := "\n[service]\nconsumes = [" + consumes + "]\n"
	return svc + dependsOn(dep, "^1.0")
}

// demoPublishes lists what the owner of the platform organization publishes,
// then what the partner publishes; libraries first, so dependencies exist.
func demoPublishes() (platformPkgs, partnerPkgs []demoPackage) {
	cdep := "@" + platform + "/" + common
	pay := fmt.Sprintf("%q", "@"+platform+"/"+payments)
	ord := fmt.Sprintf("%q", "@"+platform+"/"+orders)
	platformPkgs = []demoPackage{
		{platform, common, "1.0.0", ""},
		{platform, common, "1.1.0", ""},
		{platform, common, "2.0.0", ""},
		{platform, payments, "1.0.0", service("", cdep)},
		{platform, payments, "1.1.0", service("", cdep)},
		{platform, orders, "1.0.0", service(pay, cdep)},
		{platform, orders, "1.1.0", service(pay, cdep)},
	}
	partnerPkgs = []demoPackage{{partner, storefr, "1.0.0", service(ord, cdep)}}
	return platformPkgs, partnerPkgs
}

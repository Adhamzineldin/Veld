//go:build loadtest

package loadtest

import (
	"bytes"
	"crypto/rand"
	"fmt"
	"net/http"
	"sort"
	"sync"
	"testing"
	"time"

	"github.com/Adhamzineldin/Veld/registry/internal/server/servertest"
)

const (
	// packageSize is the contract size of the test package: 1 MiB of random
	// bytes, which gzip cannot shrink, so the upload is about 1 MB.
	packageSize = 1 << 20

	concurrency = 50 // concurrent downloads and concurrent publishes
	singleRuns  = 10 // sequential runs behind each single-request median

	org     = "loadorg"
	pkg     = "bulk"
	pkgPath = "/api/v1/packages/" + org + "/" + pkg
	// downloadVersion is published first and downloaded by every read test.
	downloadVersion = "1.0.0"

	publishTarget  = 2 * time.Second        // publish a 1 MB package under this
	downloadTarget = 500 * time.Millisecond // download under this
)

// stats summarises a set of request latencies.
type stats struct {
	n                     int
	min, median, p95, max time.Duration
}

func summarise(d []time.Duration) stats {
	s := append([]time.Duration(nil), d...)
	sort.Slice(s, func(i, j int) bool { return s[i] < s[j] })
	at := func(p float64) time.Duration {
		i := int(float64(len(s)-1) * p)
		return s[i]
	}
	return stats{n: len(s), min: s[0], median: at(0.5), p95: at(0.95), max: s[len(s)-1]}
}

func (s stats) String() string {
	return fmt.Sprintf("n=%d min=%v median=%v p95=%v max=%v", s.n, s.min, s.median, s.p95, s.max)
}

// randomContract returns packageSize random bytes as the package's contract.
func randomContract(t *testing.T) string {
	t.Helper()
	b := make([]byte, packageSize)
	if _, err := rand.Read(b); err != nil {
		t.Fatal(err)
	}
	return string(b)
}

// setup starts a server on a fresh database with one user who owns org.
func setup(t *testing.T) (*servertest.Env, servertest.Session) {
	t.Helper()
	e := servertest.New(t)
	s := e.Register("load@example.com", "loaduser", "correct horse battery")
	e.CreateOrg(s, org)
	return e, s
}

// publish uploads one version and returns the request latency. It reports
// (not fails) on error, so it is safe to call from goroutines.
func publish(t *testing.T, e *servertest.Env, s servertest.Session, data []byte, version string) time.Duration {
	start := time.Now()
	r, err := e.Publish(s, org, pkg, version, data)
	d := time.Since(start)
	if err != nil || r.Status != http.StatusCreated {
		t.Errorf("publish %s: status %d err %v", version, r.Status, err)
	}
	return d
}

// download fetches one version and returns the latency. It checks the body
// against the bytes that were published.
func download(t *testing.T, e *servertest.Env, version string, want []byte) time.Duration {
	start := time.Now()
	r, err := e.Do(http.MethodGet, pkgPath+"/"+version+"/download", "", nil)
	d := time.Since(start)
	if err != nil || r.Status != http.StatusOK {
		t.Errorf("download %s: status %d err %v", version, r.Status, err)
	} else if !bytes.Equal(r.Body, want) {
		t.Errorf("download %s: body differs from the published tarball", version)
	}
	return d
}

// TestSinglePublishAndDownload measures one 1 MB publish and one download at
// a time, for the medians behind the single-request targets.
func TestSinglePublishAndDownload(t *testing.T) {
	e, s := setup(t)
	contract := randomContract(t)

	var pub []time.Duration
	var first []byte
	for i := 0; i < singleRuns; i++ {
		version := fmt.Sprintf("1.0.%d", i)
		data := servertest.Tarball(t, org, pkg, version, contract)
		if i == 0 {
			first = data
		}
		pub = append(pub, publish(t, e, s, data, version))
	}
	t.Logf("tarball size: %d bytes (%.2f MiB)", len(first), float64(len(first))/(1<<20))
	ps := summarise(pub)
	t.Logf("publish 1 MB, sequential: %s", ps)
	if ps.median > publishTarget {
		t.Errorf("publish median %v exceeds target %v", ps.median, publishTarget)
	}

	var dl []time.Duration
	for i := 0; i < singleRuns; i++ {
		dl = append(dl, download(t, e, downloadVersion, first))
	}
	ds := summarise(dl)
	t.Logf("download 1 MB, sequential: %s", ds)
	if ds.median > downloadTarget {
		t.Errorf("download median %v exceeds target %v", ds.median, downloadTarget)
	}
}

// TestConcurrentDownloads runs 50 downloads of one 1 MB package at once.
func TestConcurrentDownloads(t *testing.T) {
	e, s := setup(t)
	data := servertest.Tarball(t, org, pkg, downloadVersion, randomContract(t))
	publish(t, e, s, data, downloadVersion)

	lat := make([]time.Duration, concurrency)
	var wg sync.WaitGroup
	start := time.Now()
	for i := 0; i < concurrency; i++ {
		wg.Add(1)
		go func(i int) {
			defer wg.Done()
			lat[i] = download(t, e, downloadVersion, data)
		}(i)
	}
	wg.Wait()
	wall := time.Since(start)

	cs := summarise(lat)
	t.Logf("%d concurrent downloads: wall=%v %s", concurrency, wall, cs)
	if cs.p95 > downloadTarget {
		t.Errorf("concurrent download p95 %v exceeds target %v", cs.p95, downloadTarget)
	}
}

// TestConcurrentPublishes runs 50 publishes of 1 MB packages at once, each a
// new version of the same package.
func TestConcurrentPublishes(t *testing.T) {
	e, s := setup(t)
	contract := randomContract(t)
	bodies := make([][]byte, concurrency)
	for i := range bodies {
		bodies[i] = servertest.Tarball(t, org, pkg, fmt.Sprintf("2.0.%d", i), contract)
	}

	lat := make([]time.Duration, concurrency)
	var wg sync.WaitGroup
	start := time.Now()
	for i := 0; i < concurrency; i++ {
		wg.Add(1)
		go func(i int) {
			defer wg.Done()
			lat[i] = publish(t, e, s, bodies[i], fmt.Sprintf("2.0.%d", i))
		}(i)
	}
	wg.Wait()
	wall := time.Since(start)

	cs := summarise(lat)
	t.Logf("%d concurrent publishes: wall=%v %s", concurrency, wall, cs)
	if cs.p95 > publishTarget {
		t.Errorf("concurrent publish p95 %v exceeds target %v", cs.p95, publishTarget)
	}
}

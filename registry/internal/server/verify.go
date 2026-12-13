package server

import (
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"os"
	"strings"

	"github.com/Adhamzineldin/Veld/registry/internal/server/db"
	"github.com/Adhamzineldin/Veld/registry/internal/server/storage"
)

// VerifyReport lists what was checked and every stored file that is missing,
// truncated or changed since publish.
type VerifyReport struct {
	Checked  int
	Problems []string
}

// VerifyStorage checks every live tarball in storageDir against the sha256 and
// size recorded in the database. It never writes: it does not create or migrate
// the schema (a database that is missing it is an error), and a missing directory
// is an error, not something to create. Every problem is collected, not just the first.
func VerifyStorage(dsn, storageDir string) (VerifyReport, error) {
	var rep VerifyReport
	database, err := db.OpenExisting(dsn)
	if err != nil {
		return rep, fmt.Errorf("open db: %w", err)
	}
	defer database.Close()
	tarballs, err := database.ListLiveTarballs()
	if err != nil {
		return rep, fmt.Errorf("list tarballs: %w", err)
	}
	if info, err := os.Stat(storageDir); err != nil || !info.IsDir() {
		return rep, fmt.Errorf("storage directory %s does not exist", storageDir)
	}
	store, err := storage.NewLocal(storageDir)
	if err != nil {
		return rep, fmt.Errorf("open storage: %w", err)
	}
	for _, t := range tarballs {
		rep.Checked++
		if problem := checkTarball(store, t); problem != "" {
			rep.Problems = append(rep.Problems, problem)
		}
	}
	return rep, nil
}

// checkTarball returns "" when the stored file matches its record.
func checkTarball(store storage.Backend, t db.StoredTarball) string {
	rc, err := store.Get(t.Key)
	if errors.Is(err, fs.ErrNotExist) {
		return fmt.Sprintf("missing: %s (%s)", t.Label, t.Key)
	}
	if err != nil {
		return fmt.Sprintf("unreadable: %s (%s): %v", t.Label, t.Key, err)
	}
	defer rc.Close()
	h := sha256.New()
	n, err := io.Copy(h, rc)
	if err != nil {
		return fmt.Sprintf("unreadable: %s (%s): %v", t.Label, t.Key, err)
	}
	if n != t.Size {
		return fmt.Sprintf("corrupt: %s (%s): size %d, recorded %d", t.Label, t.Key, n, t.Size)
	}
	if !strings.EqualFold(hex.EncodeToString(h.Sum(nil)), t.SHA256) {
		return fmt.Sprintf("corrupt: %s (%s): sha256 differs from the record", t.Label, t.Key)
	}
	return ""
}

package server

import (
	"fmt"
	"os"
	"time"

	"github.com/Adhamzineldin/Veld/registry/internal/server/blobs"
	"github.com/Adhamzineldin/Veld/registry/internal/server/db"
	"github.com/Adhamzineldin/Veld/registry/internal/server/storage"
)

// OrphanReport is what OrphanBlobs found and, with deletion, removed.
type OrphanReport struct {
	Orphans []blobs.Orphan
	Bytes   int64 // total size of Orphans
	Deleted int   // files removed (always 0 unless deletion was asked for)
	Kept    int   // files a publish claimed or rewrote while the command ran
}

// OrphanBlobs lists the stored files that no version row refers to and are
// older than minAge. It only reads unless del is set; then it removes each one
// under the blob's own lock, so it cannot race a publish. It opens the
// database like verify does: never migrating the schema.
func OrphanBlobs(dsn, storageDir string, minAge time.Duration, del bool) (OrphanReport, error) {
	var rep OrphanReport
	if info, err := os.Stat(storageDir); err != nil || !info.IsDir() {
		return rep, fmt.Errorf("storage directory %s does not exist", storageDir)
	}
	database, err := db.OpenExisting(dsn)
	if err != nil {
		return rep, fmt.Errorf("open db: %w", err)
	}
	defer database.Close()
	backend, err := storage.NewLocal(storageDir)
	if err != nil {
		return rep, fmt.Errorf("open storage: %w", err)
	}
	store := blobs.New(database, backend)
	now := time.Now()
	orphans, err := store.FindOrphans(now, minAge)
	if err != nil {
		return rep, err
	}
	rep.Orphans = orphans
	for _, o := range orphans {
		rep.Bytes += o.Size
	}
	if !del {
		return rep, nil
	}
	for _, o := range orphans {
		removed, err := store.DeleteOrphan(o, now, minAge)
		if err != nil {
			return rep, fmt.Errorf("delete %s: %w", o.Key, err)
		}
		if removed {
			rep.Deleted++
		} else {
			rep.Kept++
		}
	}
	return rep, nil
}

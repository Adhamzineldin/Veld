package server

import (
	"context"
	"fmt"
	"os"

	"github.com/Adhamzineldin/Veld/registry/internal/server/blobs"
	"github.com/Adhamzineldin/Veld/registry/internal/server/db"
	"github.com/Adhamzineldin/Veld/registry/internal/server/storage"
)

// MigrateStorage moves every live tarball stored under a legacy key to its
// content-addressed blob key (blobs.Store.MigrateLegacy). With dryRun it only
// reports what would move: it opens the database read-only, does not migrate
// the schema and writes nothing. A real run opens the database like the
// server does, so it applies pending schema migrations first. Both are safe to
// repeat: a version already migrated is not listed again, and one that failed
// stays on its legacy key and keeps serving.
func MigrateStorage(ctx context.Context, dsn, storageDir string, dryRun bool) (blobs.MigrateReport, error) {
	var rep blobs.MigrateReport
	if info, err := os.Stat(storageDir); err != nil || !info.IsDir() {
		return rep, fmt.Errorf("storage directory %s does not exist", storageDir)
	}
	open := db.Open
	if dryRun {
		open = db.OpenExisting
	}
	database, err := open(dsn)
	if err != nil {
		return rep, fmt.Errorf("open db: %w", err)
	}
	defer database.Close()
	backend, err := storage.NewLocal(storageDir)
	if err != nil {
		return rep, fmt.Errorf("open storage: %w", err)
	}
	store := blobs.New(database, backend)
	if dryRun {
		return store.PlanLegacy(ctx)
	}
	return store.MigrateLegacy(ctx)
}

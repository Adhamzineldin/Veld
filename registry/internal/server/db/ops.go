package db

import "context"

// Ping checks that the database answers. The readiness probe uses it with a
// short deadline supplied by the caller.
func (d *DB) Ping(ctx context.Context) error { return d.conn.PingContext(ctx) }

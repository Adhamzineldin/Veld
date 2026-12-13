-- Lets the periodic sweep of ended sessions find expired rows without reading
-- the whole table.
CREATE INDEX IF NOT EXISTS sessions_expires_at ON sessions(expires_at);

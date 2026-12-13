-- The last 30-second TOTP step a user's code was accepted for. A code at or
-- before this step is a replay and is refused. 0 means no code accepted yet.
ALTER TABLE users ADD COLUMN IF NOT EXISTS totp_last_step BIGINT NOT NULL DEFAULT 0;

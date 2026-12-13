-- The time (Unix seconds) at which the account last ended its sessions on
-- purpose: a password change or "log out everywhere". A pending second-factor
-- sign-in token issued at or before it is refused, so the old credentials
-- cannot finish a sign-in after the user took that step. 0 means never.
ALTER TABLE users ADD COLUMN IF NOT EXISTS credentials_changed_at BIGINT NOT NULL DEFAULT 0;

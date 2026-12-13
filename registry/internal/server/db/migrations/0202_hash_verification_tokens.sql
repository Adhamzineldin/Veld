-- Email verification tokens are now stored as a SHA-256 hash (hex), so a copy
-- of the table cannot verify an address. A hash cannot be made from the old
-- clear values on a live link, and the clear values are secrets that must not
-- stay in the table: every unused token is removed. A user whose link was
-- issued before this migration asks for a new one (resend-verification).
DELETE FROM email_verification_tokens;

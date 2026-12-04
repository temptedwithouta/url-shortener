CREATE TABLE short_urls
(
    alias             TEXT PRIMARY KEY,
    original_url      TEXT        NOT NULL,
    delete_token_hash BYTEA       NOT NULL,
    expires_at        TIMESTAMPTZ,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT now()
);
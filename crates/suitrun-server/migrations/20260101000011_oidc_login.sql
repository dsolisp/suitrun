-- OIDC login: store issuer alongside subject; short-lived single-use login state.

ALTER TABLE users ADD COLUMN IF NOT EXISTS oidc_issuer TEXT;

CREATE UNIQUE INDEX IF NOT EXISTS users_oidc_identity_idx
    ON users (oidc_issuer, oidc_subject)
    WHERE oidc_issuer IS NOT NULL AND oidc_subject IS NOT NULL;

CREATE TABLE oidc_login_states (
    state TEXT PRIMARY KEY,
    nonce TEXT NOT NULL,
    pkce_verifier TEXT NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX oidc_login_states_expires_idx ON oidc_login_states (expires_at);

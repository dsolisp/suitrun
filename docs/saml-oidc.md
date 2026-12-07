# OIDC and SAML

Suitrun authenticates local users out of the box. **OIDC login** is available when you configure an issuer, client id, and public URL.

## OIDC (built-in)

Set:

```bash
SUITRUN_PUBLIC_URL=https://suitrun.example
SUITRUN_OIDC_ISSUER=https://keycloak.example/realms/suitrun
SUITRUN_OIDC_CLIENT_ID=suitrun
# Optional for confidential clients:
# SUITRUN_OIDC_CLIENT_SECRET=...
```

`SUITRUN_PUBLIC_URL` is the browser-reachable base URL of this Suitrun instance (no trailing slash). The callback is derived as `{SUITRUN_PUBLIC_URL}/api/v1/auth/oidc/callback`. Register that exact redirect URI on the IdP.

Status: `GET /api/v1/integrations/oidc` returns `{ enabled, issuer, client_id, login_path }`. `enabled` is true only when issuer, client id, and public URL are all set.

### Flow

1. The login page shows **Sign in with SSO** when `enabled` is true.
2. `GET /api/v1/auth/oidc/login` starts the authorization-code flow with PKCE (openidconnect crate), stores `state` / `nonce` / PKCE verifier server-side (short-lived, single-use), and redirects to the IdP.
3. `GET /api/v1/auth/oidc/callback` exchanges the code, verifies the ID token signature against the issuer JWKS, and checks `iss`, `aud`, `exp`, and `nonce`.
4. Suitrun finds or creates the user, then issues the normal session. The browser is redirected to `/login#token=…&csrf_token=…` (fragment) so the SPA can store the session.

### Identity

- Preferred key: IdP `iss` + `sub` (stored as `users.oidc_issuer` / `users.oidc_subject`).
- Linking an existing account by email requires a **verified** email claim (`email_verified=true`). Unverified email never links to an existing user.
- First login also requires a verified email claim to create the account. New OIDC users get the `tester` global role. There is no IdP group → Suitrun role mapping.

Recommended IdPs: Keycloak, Authentik, Auth0, Okta.

## SAML / LDAP (via external IdP)

Suitrun does **not** implement a native SAML or LDAP stack. Use an IdP bridge:

1. Deploy [Keycloak](https://www.keycloak.org/) or [Authentik](https://goauthentik.io/).
2. Connect SAML or LDAP upstream identity sources to the IdP.
3. Expose a single OIDC client to Suitrun as above.

## Roles

Assign Suitrun roles (`admin`, `lead`, `tester`, `viewer`) via project memberships after first login. IdP groups are not mapped automatically.

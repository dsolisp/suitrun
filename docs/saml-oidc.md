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

| Variable | Required | Purpose |
|----------|----------|---------|
| `SUITRUN_PUBLIC_URL` | yes (for OIDC) | Browser-reachable base URL of this Suitrun instance (no trailing slash). Callback is `{SUITRUN_PUBLIC_URL}/api/v1/auth/oidc/callback`. |
| `SUITRUN_OIDC_ISSUER` | yes | IdP issuer URL used for discovery (`/.well-known/openid-configuration`). |
| `SUITRUN_OIDC_CLIENT_ID` | yes | OIDC client id registered at the IdP. |
| `SUITRUN_OIDC_CLIENT_SECRET` | no | Set for confidential clients; omit for public clients (PKCE-only). |
| `SUITRUN_OIDC_ALLOWED_DOMAINS` | no | Comma-separated email domains allowed for **first-time** OIDC account creation (e.g. `acme.com,corp.io`). Empty = any verified email. Existing users can still link OIDC. |

Register the derived callback URL as the redirect URI on the IdP.

Status: `GET /api/v1/integrations/oidc` returns `{ enabled, issuer, client_id, login_path }`. `enabled` is true only when issuer, client id, and public URL are all set.

### Flow

1. The login page shows **Sign in with SSO** when `enabled` is true.
2. `GET /api/v1/auth/oidc/login` starts the authorization-code flow with PKCE (openidconnect crate), stores `state` / `nonce` / PKCE verifier server-side (short-lived, single-use), and redirects to the IdP.
3. `GET /api/v1/auth/oidc/callback` exchanges the code, verifies the ID token signature against the issuer JWKS, and checks `iss`, `aud`, `exp`, and `nonce`.
4. Suitrun finds or creates the user, then issues the normal session. The browser is redirected to `/login#token=…` (fragment) so the SPA can store the session.

### Identity

- Preferred key: IdP `iss` + `sub` (stored as `users.oidc_issuer` / `users.oidc_subject`).
- A verified email from the IdP (`email_verified=true`) links to an existing local account with the same email, including the bootstrap admin. Only point Suitrun at an IdP you trust to verify emails.
- First login requires a verified email claim to create an account. New OIDC users get the **tester** global role. There is no IdP group → Suitrun role mapping.
- When `SUITRUN_OIDC_ALLOWED_DOMAINS` is set, first-time provisioning rejects verified emails outside that list and redirects the browser to `/login#error=domain_not_allowed` (exact domain match only; lookalikes like `evil-acme.io` or `sub.acme.io` are rejected when `acme.io` is listed).

Recommended IdPs: Keycloak, Authentik, Auth0, Okta.

## SAML / LDAP (via external IdP)

Suitrun does **not** implement a native SAML or LDAP stack. Use an IdP bridge:

1. Deploy [Keycloak](https://www.keycloak.org/) or [Authentik](https://goauthentik.io/).
2. Connect SAML or LDAP upstream identity sources to the IdP.
3. Expose a single OIDC client to Suitrun as above.

## Roles

New OIDC users start as `tester`. Change global roles or deactivate users with `PATCH /api/v1/admin/users/{id}` (requires `users.manage`), or from the Admin UI. IdP groups are not mapped automatically.

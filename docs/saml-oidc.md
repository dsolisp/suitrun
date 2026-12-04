# OIDC and SAML

Suitrun authenticates local users out of the box and supports **OIDC** via environment configuration.

## OIDC (built-in path)

Set:

```bash
SUITRUN_OIDC_ISSUER=https://keycloak.example/realms/suitrun
SUITRUN_OIDC_CLIENT_ID=suitrun
SUITRUN_OIDC_CLIENT_SECRET=...
SUITRUN_PUBLIC_URL=https://suitrun.example
```

Check status: `GET /api/v1/integrations/oidc`.

Recommended IdPs: Keycloak, Authentik, Auth0, Okta.

## SAML / LDAP (via external IdP)

Suitrun does **not** implement a native SAML or LDAP stack in M3. Use an IdP bridge:

1. Deploy [Keycloak](https://www.keycloak.org/) or [Authentik](https://goauthentik.io/).
2. Connect SAML or LDAP upstream identity sources to the IdP.
3. Expose a single OIDC client to Suitrun as above.

This keeps protocol complexity outside the Suitrun binary while meeting mid-size SSO requirements.

## Roles

Map IdP groups to Suitrun roles (`admin`, `lead`, `tester`, `viewer`) in your IdP or via Suitrun project memberships after first login.

# OAuth broker (experimental, optional for Rustsound 1.0.0)

Rustsound 1.0.0 uses the browser and explicit local session import by default. This component is retained for a future official integration; it is not required for local-session mode. Do not deploy it unless you intend to enable official OAuth.

The open-source desktop client is public and must never contain a SoundCloud client secret. This small Python 3 standard-library service exchanges authorization codes and rotates refresh tokens through SoundCloud's official token endpoint. The desktop generates PKCE S256 and state; the registered callback returns to loopback. The service is a **trusted** component: it receives authorization codes and refresh tokens. Only deploy it on infrastructure you control, and disclose that processing to users.

## Setup

1. Register your own application at https://developers.soundcloud.com/docs/api/register-app. SoundCloud currently requires confidential client credentials. Confirm your app is approved and that the portal accepts the exact loopback URI `http://127.0.0.1:17891/oauth/callback`. If loopback is not accepted, this implementation needs a different registered HTTPS callback architecture; do not use an unregistered redirect.
2. On your Linux server with Python 3.10+ set environment variables via your service manager's private environment file (mode 0600, not in Git):

```
RUSTSOUND_SC_CLIENT_ID=YOUR_REGISTERED_CLIENT_ID
RUSTSOUND_SC_CLIENT_SECRET=YOUR_PRIVATE_SECRET
RUSTSOUND_OAUTH_REDIRECT=http://127.0.0.1:17891/oauth/callback
RUSTSOUND_BROKER_PORT=8787
```

Run `python3 server.py` as an unprivileged user. The broker binds to 127.0.0.1 only. Put it behind a production TLS reverse proxy, e.g. Nginx or Caddy, with a publicly trusted certificate. Configure exact `POST /v1/token` routing without redirects, request body limit 16 KiB, per-client rate and connection limits, request timeouts, disabled access/body/debug logs on this route, no caching, and no CORS. Do not expose port 8787 directly. The built-in global limit (90 requests/minute) is a backstop, not sufficient anti-abuse protection for a public service. Review and test service hardening, monitoring and upstream limits before public use. Use a staging deployment first.
3. On the Windows build/development machine use PowerShell:

```powershell
$env:RUSTSOUND_SC_CLIENT_ID = 'YOUR_REGISTERED_CLIENT_ID'
$env:RUSTSOUND_OAUTH_REDIRECT = 'http://127.0.0.1:17891/oauth/callback'
$env:RUSTSOUND_OAUTH_BROKER = 'https://auth.YOUR_DOMAIN/v1/token'
cargo run -p rc-app --locked
```

Those three **public** settings are also accepted at build time (compile-time defaults); runtime environment takes precedence. Do NOT set the secret on the desktop or build machine. Keep the broker URL stable: saved refresh tokens are bound to the exact configured broker URL and client ID. A change requires a new sign-in.

4. Click Automatic sign-in (optional). Choose Google/Facebook/Apple/email on the provider's page; CAPTCHA and 2FA stay in the official browser. A local callback returns the authorization code; no password or browser cookies are collected by this flow. The browser's callback acknowledgement is not proof of successful token exchange; check Rustsound's result. The app stores both tokens using Windows DPAPI in one SQLite transaction.
5. Run `python -m unittest -v` in this directory. Tests use mock exchange and localhost only. They are not live OAuth integration tests. Rust callback and PKCE tests are part of Windows CI.

## Boundaries

- This is a staged implementation, not a hosted service. No real SoundCloud credentials or approved redirect are bundled. Automatic sign-in is disabled in unconfigured builds; manual existing-session mode remains available.
- Existing playback and private web API integrations still need compatibility testing and migration to the public API; official tokens may not support those endpoints. Do not advertise complete feature compatibility yet.
- CAPTCHA is not embedded or bypassed. Google's browser restrictions and SoundCloud's authentication policy must be respected.
- A single-use refresh token can be lost when the service issues the next token but the response is lost, the app crashes, or local persistence fails. A new consent flow may then be necessary. Local logout clears stored credentials; server-side disconnect/revocation is not implemented in this candidate.

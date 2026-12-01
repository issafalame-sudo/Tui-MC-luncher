# Authorizing TUI MC Launcher for Microsoft and Minecraft

Updated for dev.4, 2026-11-29. **Owner successfully created an Entra Free tenant and
dedicated public/native application: personal Microsoft accounts only, redirect
`http://localhost`, public client flows enabled, no client secret. Minecraft API approval
was requested and remains pending; the public client ID has not yet been supplied.**
A documentation-only public GitHub repository exists; actual source must not be published.
These are owner-reported registration facts, not independent service approval verification.
Real authentication/gameplay remain disabled and unvalidated. Entra registration alone
does not authorize Xbox/Minecraft resource access.
No password, client secret, borrowed launcher ID or arbitrary token is accepted by
the launch CLI. Synthetic providers exist only in Rust test builds.

> **0.1.0-dev.11 status:** unchanged. The new Home screen states once that login and
> launching are disabled until Minecraft API access is approved; Settings › Accounts shows
> account metadata only and explains the blocker; the workspace header says "login disabled".
> Launch (`L`) explains the requirement and never starts a game. No offline mode, no
> borrowed client ID, no ownership or entitlement bypass. CurseForge stays unavailable and
> is shown as such in the creation screen.

> **0.1.0-dev.10 status:** unchanged. Realms Quick Play is not exposed: Realm identifiers
> come only from the authenticated Realms API. Task history and persisted selections never
> store tokens, credentials or raw authentication responses.

> **0.1.0-dev.9 status:** unchanged. Direct world/server joining (Quick Play) reuses the
> authenticated launch path: it validates the target, then stops at the same authentication
> gate. No offline mode, no client ID borrowed, no ownership check bypassed.

> **0.1.0-dev.8 status:** unchanged. Login and gameplay remain disabled; the new console
> labels a session LIVE only from the launcher's own process record, and Prism export never
> writes credentials, tokens or account caches. No client ID is borrowed and no ownership or
> entitlement check is bypassed. CurseForge remains disabled.

> **0.1.0-dev.7 status:** unchanged. The new TUI shows account metadata only and explains
> that login and launch stay disabled until Minecraft API approval; it offers no offline mode.

> **0.1.0-dev.6 status:** unchanged — real Microsoft/Xbox/Minecraft authentication and
> gameplay stay disabled until the owner confirms Minecraft API approval. No client id is
> borrowed and no ownership/entitlement check is bypassed. The verified Linux Secret
> Service integration from dev.5 is preserved unchanged. Content features added in dev.6
> (mods, modpacks, shaders, resource packs) need no account and never launch the game.

## Confirmed Microsoft requirements and owner actions

The registration steps below are reference instructions, **not a request to register again**.
Next owner action: provide the public client ID and official approval outcome when available.
Never provide a password, refresh/access token or client secret in chat.

dev.4 implements account metadata/list/select/remove, Linux Secret Service through
libsecret `secret-tool` (explicit unavailable/locked-backend errors, no disk fallback),
and generic OAuth PKCE S256/state/loopback/device polling/refresh rotation. Only local
mock endpoints were exercised. Production `account login` and `launch` remain fail-closed;
Xbox/XSTS/Minecraft exchanges and entitlements are not fabricated. Real secure-store
success against an isolated Secret Service and native Windows/macOS adapters remain gates.

1. Sign in yourself to the [Microsoft Entra admin center](https://entra.microsoft.com).
   You need an appropriate tenant/account and application-registration privileges;
   Microsoft's current [registration guide](https://learn.microsoft.com/en-us/entra/identity-platform/quickstart-register-app)
   lists its prerequisites. If registration is unavailable, resolve account/tenant
   access with Microsoft; do not reuse another launcher's registration.
2. Open **Entra ID → App registrations → New registration**. Register your own
   launcher application. For consumer Minecraft/Xbox users choose **Personal accounts
   only**, or **Any Entra ID Tenant + Personal Microsoft accounts** if organizational
   users are deliberately supported. A workforce-only/single-tenant sample is not
   the right account audience for this launcher. Record the public **Application
   (client) ID** and supported account audience.
3. Configure a **public/native client**, not a confidential web service. Under
   **Authentication → Advanced settings → Allow public client flows**, enable **Yes**
   if using device authorization. Microsoft documents these settings in
   [desktop application configuration](https://learn.microsoft.com/en-us/entra/identity-platform/scenario-desktop-app-configuration).
   That article's workforce-specific tutorial audience is not a Minecraft approval.
4. For a system-browser authorization-code flow, configure **Mobile and desktop
   applications** with the approved loopback redirect (Microsoft documents
   `http://localhost`); implementation must use PKCE/S256 and validate state and the
   exact registered redirect. See the [authorization-code protocol](https://learn.microsoft.com/en-us/entra/identity-platform/v2-oauth2-auth-code-flow).
   Device flow has no redirect callback; do not enable implicit grants as a shortcut.
5. **Do not create/send a private client secret.** Native/public clients cannot keep
   one confidential. Keep authentication in Microsoft's real browser pages; never
   give the launcher or this chat a Microsoft password or MFA recovery code.
6. Request the resource scopes actually approved for your registration. Microsoft
   confirms that **`offline_access` must be explicitly requested on v2 endpoints to
   receive refresh tokens**. `openid`/`profile` concern OIDC identity, not Minecraft
   ownership. `User.Read` is Microsoft Graph access and is **not** a substitute for
   Xbox/Minecraft permissions. See [scopes and consent](https://learn.microsoft.com/en-us/entra/identity-platform/scopes-oidc).

## Minecraft/Xbox service approval — unresolved, requires owner follow-up

The historical official [Java Game Service API review/application page](https://help.minecraft.net/hc/en-us/articles/16254801392141-Java-Edition-Game-Service-API-Review-or-Application-Process)
timed out when fetched in this environment (again during dev.3). Older Microsoft
Xbox authentication documentation paths returned **404**. Consequently, this file
does **not** claim that a particular application form, approval policy, or a complete
current service contract has been verified.

Open the official page yourself. If it has moved, use [Minecraft Help](https://help.minecraft.net/)
or Microsoft's official developer support to request the **current Java Edition
third-party launcher authorization process**. Ask specifically for:

- Whether your application/client ID needs approval/allowlisting for Minecraft Java
  game services, and how to obtain it. Include your application's public ID, purpose,
  owner/contact and distribution plans only through their official process.
- Whether **`XboxLive.signin`** is permitted for your client/audience and the exact
  scope/resource syntax. This spelling is observed in existing launcher code, but
  its current grant/approval for this registration is **not confirmed by the generic
  OAuth documentation**. Do not blindly add guessed resource scopes.
- Whether device authorization is allowed for this Minecraft integration, or whether
  authorization code + PKCE/system browser is required. Generic Microsoft support
  for a flow does not guarantee this resource accepts it for your registration.
- The current approved Xbox Live user-token → XSTS → Minecraft token exchange
  contracts, relying party/audience, headers, expiry/error handling, user hash/XUID
  requirements and restrictions for child accounts/regions/family consent.
- The authoritative entitlement/ownership and Minecraft profile contracts, including
  subscription/Game Pass handling and how to distinguish ownership, a valid profile,
  demo access and service failures. An ID token or arbitrary boolean is not proof.

Return **only** the public application ID, enabled audience/flow/redirect settings,
the approval outcome and official documentation supplied by Microsoft/Mojang.
Redact personal contact details if unnecessary. **Never paste access/refresh/XSTS
tokens, device codes, passwords, client secrets or authorization codes into chat.**

## Confirmed protocol behavior implemented/tested without unauthorized requests

Microsoft's [device grant protocol](https://learn.microsoft.com/en-us/entra/identity-platform/v2-oauth2-device-code)
documents `/devicecode` and `/token` under the selected `common`/`consumers`/tenant
v2 authority, explicit user initiation, response expiry/interval, pending/declined/
expired/invalid-code outcomes. The core has a bounded polling-state component with
slow-down handling, not an enabled network login pretending to be authorized.

Access tokens are treated as **opaque secrets**, not decoded to depend on service
JWT internals. Refresh must use the documented token endpoint with a refresh grant,
replace a rotated refresh token, and fall back to interactive consent for revoked,
expired or insufficient grants. No refresh request is currently made without an
authorized resource configuration.

## Secure storage and the launch boundary

**dev.5 status:** the Linux Secret Service path was validated independently of
Minecraft approval with synthetic credentials in a unique namespace: store, lookup,
replace, clear, absent-after-clear and cancellation passed against the session
`ksecretd` (Fedora 44 KDE); an unreachable D-Bus fails closed. Locked-keyring
behaviour was not exercised (it would lock the owner's wallet); see TESTING.md for
the manual check. Windows/macOS adapters are still unavailable. Authentication
remains disabled; no other application's client ID is used.


- `auth::AuthProvider` supplies an authenticated profile, expiring opaque token and
  confirmed Java entitlement. `VerifiedSession` refuses denied ownership, malformed
  profiles and expired sessions. There is **no CLI to inject arbitrary grants**.
- `accounts::CredentialBackend` separates metadata and credentials. Linux uses libsecret
  Secret Service through `secret-tool`; unsupported/missing/locked backends fail explicitly,
  with **no plaintext TOML/JSON fallback**. Helper transport tests are not real vault
  integration validation. The legacy `auth::TokenStore` unavailable boundary remains
  disconnected from production login until an approved provider is implemented.
- The process engine and tests are independent of the eventual provider. Launch
  command construction, console redaction and controlled-child tests can proceed
  without making any Minecraft request with a synthetic credential.
- A real login must validate service entitlements/profile before returning a grant.
  Ownership-gated offline authentication is not yet implemented; `--offline` currently
  means **no network for preparation/runtime content**, not unauthenticated game use.
- Runtime installation and complete Vanilla file preparation do not require account
  credentials. Continue using those commands while approval is being resolved.

## Acceptance gate after approval

Implement and validate the approved exchange/secure backend; sign in only with your
explicit consent; confirm ownership/profile and refresh; then execute a real Vanilla
launch in an environment with a display/audio/GPU. Until that happens, dev.4 remains
experimental and **Phase 1 is not complete**, regardless of successful fixture tests.

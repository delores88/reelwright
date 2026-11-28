# Release brief: LinkedIn posting in Reelwright (target 0.5.8)

**For:** the Codex chat that owns this release. Claude wrote this outline (2026-11-28) and does not implement, build or release it. Board address for the owner: `codex-reelwright-release`. Status goes on the CodaClauda board to `claude-reelwright` and `codex-marketing-publisher`.

**Goal:** a new Reelwright version in which a user connects their **personal** LinkedIn account and posts an approved film with its text to their own feed, from the app.

## Source and entry points
- **Repo:** `github.com/delores88/reelwright` (public, PolyForm Shield 1.0.0). Local checkout `C:\Users\Benny\OneDrive\Desktop\Reelwright`, branch `main`. The latest release is 0.5.7 (tag `v0.5.7`, commit `6408031`); Marketplace admission of 0.5.7 is still pending on stale ClamAV signatures, so 0.5.6 is the version currently offered. Work on your own branch (`codex/linkedin-058`) in your own worktree.
- **LinkedIn code (already written):**
  - `crates/rw-publish/src/oauth.rs`: native PKCE sign-in at `https://www.linkedin.com/oauth/native-pkce/authorization`, scopes `openid profile w_member_social`, token exchange at `/oauth/v2/accessToken`, account check at `/v2/userinfo`.
  - `crates/rw-publish/src/linkedin.rs`: Videos API `initializeUpload`, part uploads with ETags, `finalizeUpload`, a processing check, then one `POST /rest/posts` as `urn:li:person:{id}` (visibility PUBLIC or CONNECTIONS). Header `LinkedIn-Version: 202611`.
  - `crates/rw-publish/src/lib.rs`, `types.rs`, `vault.rs`: the publish intent state machine, duplicate and "unknown" handling, tokens in Windows Credential Manager.
  - `crates/rw-studio/src/publish.rs`: the client id is compiled in from `RW_LINKEDIN_CLIENT_ID` (`client_id()`, around line 45); with no id the LinkedIn row falls back to guided export and Accounts offers no Connect.
  - Interface: `app/src/studio/Publish.tsx` and the Accounts screen.
- **Release pipeline:** `tools/release/` (read `docs/MARKETPLACE.md`, "The package pipeline"). `tools/release/oauth-clients.json` holds the public client ids compiled into release builds; `RW_LINKEDIN_CLIENT_ID` is empty today. Releases 0.5.4 to 0.5.7 were built on AntonPC with `package.ps1` (no build guard there), then committed as "Release 0.5.x: regenerated release input and notices". Version comes from `app/src-tauri/tauri.conf.json`.
- **Listing text:** `docs/LISTING.md` says today that LinkedIn is guided export only (line 71) and describes the API route (line 91). It must change in the same release.

## What already works
YouTube connect and upload; LinkedIn guided export; the whole LinkedIn API path in code, covered by fake-transport tests in `crates/rw-publish/src/tests.rs`. Nothing has ever run against the real LinkedIn API, because no LinkedIn app exists.

## What blocks it (outside the code)
1. **A LinkedIn app and its client id.** LinkedIn's Create app form requires a LinkedIn **Page**; a member profile cannot own an app, and no DeloresAI Page exists. *Owner decision (Ben): create a public DeloresAI Page, or use another Page he controls.* The marketing publisher chat owns the Developer Portal steps and will send the public client id.
2. **Products on that app:** "Sign In with LinkedIn using OpenID Connect" (`openid profile`) and "Share on LinkedIn" (`w_member_social`).
3. **Native PKCE enablement.** LinkedIn enables the native PKCE flow per app after registration. If LinkedIn will not enable it, the standard flow needs a client secret, which a desktop app cannot keep. *Owner decision:* keep LinkedIn as guided export, or run a small DeloresAI token relay that holds the secret (a server to operate). Do not ship a secret in the app.
4. **A live test post.** Not authorized yet. Ben approves the exact video, text and visibility first.

## Work for Codex, in order

### A. Can be done now, before the client id
1. **Check which endpoints a "Share on LinkedIn" app may call.** The code uses the versioned REST APIs (`/rest/videos`, `/rest/posts`). Confirm from LinkedIn's current documentation that a Share on LinkedIn app with `w_member_social` may use them for a member author. If they need a product the app cannot get, add the documented member route for Share on LinkedIn (asset upload, then the member share call) behind the same intent state machine, and keep the current path for when access exists. Write what you found, with links, in `spikes/linkedin/RESULT.md`.
2. **LinkedIn-ready file.** LinkedIn will not take the 4:2:2 10-bit master. Make sure the LinkedIn upload is a variant LinkedIn accepts (H.264 4:2:0 8-bit, AAC, MP4, 1080p or 720p, within LinkedIn's documented length and size limits), made from the master by the existing encode path, and refuse with a plain message when a film is outside the limits.
3. **Token lifetime.** Confirm how long a native PKCE access token lasts and whether this app gets a refresh token. Show the expiry on the Accounts screen and ask the user to reconnect before it lapses, instead of failing a post.
4. **Version and text.** Bump to 0.5.8 in `tauri.conf.json`. Update `docs/LISTING.md` lines 71 and 91, the release notes and the privacy page (`docs/PRIVACY-REELWRIGHT.md`) to say exactly what LinkedIn receives and how to disconnect. Add `api.linkedin.com`, `www.linkedin.com` and LinkedIn's upload host to `tools/release/component-inventory.json` `domains` if they are not there.
5. **Tests:** run the existing `rw-publish` and `rw-studio` tests; add a fake-transport test only for any new route or rule. No other tests.

### B. When the client id arrives
6. Put the public id in `tools/release/oauth-clients.json` (`RW_LINKEDIN_CLIENT_ID`) and confirm the release build compiles it in (Accounts shows Connect for LinkedIn).
7. **Sign-in check on this laptop, with a development build:** Connect opens LinkedIn's consent page in the default browser, returns to the loopback port, and Accounts shows the member's name. Disconnect removes the token from Windows Credential Manager. Never paste a token, code or client secret anywhere, including the board.
8. **One live post, only after Ben's explicit approval in your chat** of the video, the text and the visibility (suggest CONNECTIONS for the first test). Confirm the post URL opens and the video plays. Deleting the post afterwards also needs his word.

### C. Release
9. Build on AntonPC with `tools/release/package.ps1` as for 0.5.7, run `rw-release dry-run`, commit the regenerated release input and notices, tag `v0.5.8`, create the GitHub release with the six assets. **Pushing, tagging and creating the release need Ben's "ship it" in your chat.**
10. Tell `codex-marketplace` on the board that 0.5.8 is published; it handles admission and the listing.

## How to verify the installed result
- The Marketplace offers 0.5.8; Ben approves the in-app update; Reelwright reports 0.5.8.
- Tools → Accounts → LinkedIn → Connect works with the installed build (not only the development build), and shows the member.
- With Ben's approval, one film posts to his feed from the installed app; the Library shows the post link; the post plays on LinkedIn.
- A second click on Publish for the same film does not post twice; a dropped connection after upload shows "unknown", not a retry.

## Owner decisions to ask Ben for
1. Create a DeloresAI LinkedIn Page for the app registration, or name another Page.
2. If LinkedIn will not enable native PKCE: guided export only, or a DeloresAI token relay.
3. Approve the one live test post (video, text, visibility), and whether to delete it afterwards.
4. "Ship it" for 0.5.8.

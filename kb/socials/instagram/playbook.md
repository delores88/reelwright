# Instagram: guided setup

Verified 2026-11-29 against Meta's live docs. Facts and sources: `facts.json`. Treat the live site as the truth when it differs, and file a drift report.

Tags: **[agent]** Claude or Codex does it. **[you]** only the user can do it (passwords, 2FA, CAPTCHAs, decisions). **[app]** Reelwright does it itself (OAuth Connect, storing secrets).

## Before you start

- Reelwright posts to Instagram through the **Instagram API with Instagram Login**. The account must be **Professional** (Creator or Business). No Facebook Page is needed.
- Until DeloresAI's Meta app passes App Review, only accounts added as testers on that app can connect. Check `platform_status("instagram")` first. If it says "Waiting on DeloresAI", stop and explain that; offer the manual route in `manual.md`.
- Instagram Connect is not in current Reelwright releases yet. Until it ships, use `manual.md` for posting and only do steps 1-4 below.

## Steps

1. **[agent]** Ask which Instagram account the user wants to post from. Do not ask for its password.
2. **[agent]** Open https://www.instagram.com in the user's browser. If it shows the login page, raise a handoff.
   - **[you]** Sign in, including any 2FA code or CAPTCHA. Press Done.
3. **[agent]** Check the account type: More (bottom left) > Settings. Under **For professionals**, look for **Account type and tools**. If the settings show **Creator tools and controls** or **Business tools and controls**, the account is already professional: tick the checklist step and skip to step 6.
4. **[you]** Decide Creator or Business. Explain in one line each:
   - Creator: for people who make content. Business: for shops, brands and organizations. Either works for Reelwright.
   - Warn: if the account is private, switching makes it **public** and accepts all pending follow requests.
5. **[agent]** With the user's go-ahead, switch it (instagram.com path, see `ui-notes.md`):
   - More > Settings > Account type and tools > Switch to professional account > choose Creator or Business > Next.
   - **[you]** Pick the category that best describes you (it does not decide Creator vs Business).
   - **[agent]** Click Done, then Continue to confirm. Skip the optional contact details unless the user wants them.
6. **[agent]** If the account is linked to a Facebook Page that requires Page Publishing Authorization, tell the user that publishing stays blocked until they finish it in Facebook. Do not try to complete it for them.
7. **[app]** Run Connect (`connect_start("instagram")`). The app opens Instagram's consent page in the browser.
   - **[you]** Check it is the right account and click Allow. If Instagram asks for the password again, type it yourself.
   - **[app]** The sign-in helper swaps the code for a 60-day token. The token goes straight into Windows Credential Manager. The agent never sees it.
8. **[agent]** Confirm with `platform_status("instagram")`: Connected, account name, expiry about 60 days out.
9. **[you]** Optional: decide whether to make a test post. If yes, **[app]** `test_post` with its own approval card, then **[agent]** share the post link.

## After setup

- **[app]** Refreshes the token by itself after it is 24 hours old and well before 60 days. If a refresh fails or the token expired, the platform list shows "Reconnect".
- **[app]** Checks `content_publishing_limit` before each post. Meta's docs disagree on 50 vs 100 posts per 24 hours, so the app uses the number the API returns.

## Developer side (DeloresAI, done once)

1. Meta app: use case **Other**, type **Business**; add the **Instagram** product; set up **Instagram business login** with the relay's https redirect URL. Also add the deauthorize and data-deletion callback URLs.
2. Request `instagram_business_basic` and `instagram_business_content_publish`; remove other default permissions.
3. Complete **Business Verification** for DeloresAI and connect the business to the app.
4. Submit **App Review** with one screencast per permission (Connect, then a Reel publish). Until approved, add each test account under App Roles and accept the invite on that account.
5. Run the relay: it holds the app secret, swaps the code (strip a trailing `#_`), swaps the short-lived token for a long-lived one, and returns it to the app. It stores nothing. Refresh needs no secret, so the app refreshes directly.
6. Video upload decision (open): Meta documents resumable upload (`rupload.facebook.com`) only for Facebook Login. For Instagram Login the documented route is `video_url`, a public https URL Meta fetches. Test resumable upload with an Instagram Login token on a tester account. If it is refused, the app needs a short-lived public URL for each upload, for example a signed, expiring URL on the relay.

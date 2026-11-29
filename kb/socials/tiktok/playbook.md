# TikTok: guided setup

Verified 2026-11-29 against TikTok's live developer docs and Help Center. Facts and sources: `facts.json`. Treat the live site as the truth when it differs, and file a drift report.

Tags: **[agent]** Claude or Codex does it. **[you]** only the user can do it. **[app]** Reelwright does it itself.

## Before you start

- TikTok Connect isn't in current Reelwright releases. Until it ships, use `manual.md`.
- Reelwright plans two modes:
  - **Upload (version 1):** the video lands in the user's TikTok inbox and they tap Post in the TikTok app.
  - **Direct Post (version 2):** Reelwright posts the video itself, after TikTok's audit.
- **Before the audit, Direct Post is almost unusable:**
  - The account must be **private**.
  - The post is visible only to the user.
  - At most 5 people per day can post through the app.

## Steps

1. **[agent]** Ask which TikTok account to use. A new account may need phone or email verification.
   - **[you]** Finish that in the TikTok app.
2. **[app]** Run Connect (`connect_start("tiktok")`). The browser opens TikTok's authorization page.
   - **[you]** Sign in (including any CAPTCHA or code). Check the permissions and click **Authorize** (or **Continue**). Unconfirmed label.
   - **[app]** The sign-in helper swaps the code for tokens; the app stores them in Windows Credential Manager. TikTok renews them through the helper too.
3. **[agent]** Check `platform_status("tiktok")`. If the user turned off a permission on the consent screen, explain what won't work and offer to Connect again.
4. **[agent]** Explain how posting works today:
   - **Upload mode:** after Reelwright sends a film, TikTok shows a notification. Open it in the TikTok app, add sounds or edits, choose who can see it, and tap **Post**.
   - At most 5 unposted uploads can wait in the inbox per 24 hours.
5. **[you]** Optional test: **[app]** `test_post` in Upload mode. Then open the TikTok notification on your phone to finish it.

## Direct Post (after DeloresAI's audit)

- **[app]** Before each post, reads the creator's current options. It shows the nickname, a privacy menu with **no** default, and the comment, duet and stitch switches (off by default, greyed out if the account turned them off). It also shows the commercial-content switch and the music usage notice. These are TikTok requirements.
- **[you]** Choose who can see the post and confirm. Reelwright blocks films longer than the account's allowed length.
- About 15 Direct Posts per account per day, counted across every app the account uses.

## Developer side (DeloresAI, done once)

1. Register an app owned by the DeloresAI **organization**. Platform **Desktop**:
   - verified website URL;
   - redirect `http://127.0.0.1:*/callback/` (wildcard port).
2. Add **Login Kit** and **Content Posting API**, with scopes `user.info.basic`, `video.upload`, and later `video.publish`. Enable **Direct Post** when ready.
3. Desktop PKCE uses a **hex** SHA-256 challenge, not base64url.
4. The client secret is needed for exchange, refresh and revoke, so the relay handles all three.
5. Refresh tokens rotate: always store the new one.
6. Submit app review with demo videos recorded in a sandbox (up to 10 of your own accounts). Then apply for the Direct Post audit at https://developers.tiktok.com/application/content-posting-api.
7. Open question: TikTok's review guidelines name iOS, Android and web only. Whether a desktop-only app passes review is not documented.

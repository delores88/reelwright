# YouTube: guided setup

Verified 2026-11-29 against Google's live docs. Facts and sources: `facts.json`. Treat the live site as the truth when it differs, and file a drift report.

Tags: **[agent]** Claude or Codex does it. **[you]** only the user can do it. **[app]** Reelwright does it itself.

## Before you start

- YouTube Connect works in current releases. It uses Google's desktop sign-in with a loopback redirect, so no relay is needed.
- **New since 2026-11-02:** uploads from apps Google has not audited are no longer forced to private. Uploads use the visibility the user picks.
- All Reelwright users share DeloresAI's project quota of **100 uploads a day**, which resets at midnight Pacific. If it runs out, posting waits until the reset.

## Steps

1. **[agent]** Ask which Google account and channel the user wants to post to.
2. **[app]** Run Connect (`connect_start("youtube")`). The browser opens Google's sign-in.
   - **[you]** Sign in, including 2FA. Choose the right account and the brand channel if Google asks.
   - **[you]** If Google shows "Google hasn't verified this app", decide whether to continue: **Advanced** > **Go to ... (unsafe)**. Explain that this means Google's review of DeloresAI's app isn't finished. It is not a virus warning.
   - **[you]** Click **Allow** (or **Continue**).
   - **[app]** Stores the refresh token in Windows Credential Manager.
3. **[agent]** Check `platform_status("youtube")`. If the error is `youtubeSignupRequired`, the account has no channel. Go to step 4. Otherwise skip to step 5.
4. **[agent]** Create the channel on youtube.com: profile picture > **Settings** > **Add or manage channel(s)** > **Create a channel**.
   - **[you]** Choose the channel name, handle and picture. Then **[app]** run Connect again.
5. **[agent]** If the film is longer than 15 minutes, check verification at youtube.com/account_features ("Features that require phone verification").
   - **[you]** If it isn't enabled, verify at youtube.com/verify. It needs a phone number and a code.
   - Custom thumbnails also need this.
6. **[agent]** Remind the user that square or vertical videos of 3 minutes or less become **Shorts**. Use the 16:9 export to keep a normal video.
7. **[you]** Optional test post: choose **Private** or **Unlisted**. **[app]** `test_post`. **[agent]** Share the watch link.

## After setup

- **[app]** Refreshes the hourly access token by itself. It shows **Reconnect** on `invalid_grant`, for example after the user removed access, after 6 months unused, or when DeloresAI's consent screen is in Testing (7-day expiry).
- **[app]** Always sends `privacyStatus`, `selfDeclaredMadeForKids` and `hasPaidProductPlacement` explicitly.

## Developer side (DeloresAI, done once)

1. Google Cloud project with the YouTube Data API v3. OAuth client type **Desktop app**. The client secret isn't confidential for desktop apps; use PKCE (S256).
2. Set the OAuth consent screen to **In production**. In **Testing**, only 100 listed test users can sign in and their tokens expire after 7 days.
3. Verify the app for the scopes it requests (scope justification, an unlisted demo video, a privacy policy and a verified domain). Until then, users see the "unverified app" screen and the app is capped at 100 users in total.
4. If 100 uploads a day for all users is not enough, file the YouTube API Services Audit and Quota Extension Form. Public uploads no longer need the audit.

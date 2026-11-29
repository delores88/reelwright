# YouTube: errors and fixes

Sources: [API errors](https://developers.google.com/youtube/v3/docs/errors), [videos.insert](https://developers.google.com/youtube/v3/docs/videos/insert), [desktop OAuth](https://developers.google.com/identity/protocols/oauth2/native-app), [resumable upload](https://developers.google.com/youtube/v3/guides/using_resumable_upload_protocol). Checked 2026-11-29.

## Sign-in

| Error | Meaning | What to do |
|---|---|---|
| `access_denied` | The user clicked Cancel or Deny | Run Connect again if they want to |
| `redirect_uri_mismatch` | The redirect doesn't match the client type | Use a **Desktop app** client with a loopback redirect |
| `disallowed_useragent` | Sign-in opened in an embedded browser | Open the system browser |
| `invalid_grant` | Refresh token revoked or expired (6 months unused, 7-day Testing expiry, token limit, password change), or a bad PKCE verifier | **[you]** Connect again. DeloresAI: move the consent screen to In production. |
| `admin_policy_enforced`, `org_internal` | A Workspace admin blocks the app, or the app is internal-only | **[you]** Ask your admin, or use a personal account |
| "Google hasn't verified this app" | OAuth verification is pending | **[you]** Decide whether to continue via Advanced |

## Upload

| Error | HTTP | Meaning | What to do |
|---|---|---|---|
| `youtubeSignupRequired` | 401 | The account has no YouTube channel | Create a channel (playbook step 4) |
| `quotaExceeded` | 403 | The shared quota of 100 uploads a day is used up | Wait for midnight Pacific. DeloresAI: request a quota extension. |
| `uploadLimitExceeded` | 400 | The channel's own daily upload limit (no published number) | Try tomorrow; verify the channel |
| `insufficientPermissions` | 403 | The token lacks an upload scope | Connect again and grant all requested permissions |
| `forbidden` | 403 | Not authorized for this request | Check the account and channel; Connect again |
| `forbiddenPrivacySetting` | 403 | The privacy setting is not allowed | Pick Private, Unlisted or Public |
| `invalidTitle` / `invalidDescription` / `invalidTags` | 400 | Empty or too-long title (100 chars), description (5000 bytes) or tags (500 chars) | Shorten them |
| `invalidCategoryId` | 400 | Unknown category | Use a category from videoCategories.list |
| `mediaBodyRequired` | 400 | No video bytes were sent | Re-run the upload |
| 404 on the session URI | 404 | The resumable session expired | Start a new upload |
| 500/502/503/504, dropped connection | 5xx | Temporary error | Resume with backoff (`Content-Range: bytes */TOTAL`) |
| 403 on thumbnails.set | 403 | The channel can't use custom thumbnails | **[you]** Verify by phone |
| Video over 15 min rejected or stuck | - | The account isn't verified | **[you]** Verify at youtube.com/verify |

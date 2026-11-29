# Instagram: errors and fixes

Sources: [error codes](https://developers.facebook.com/docs/instagram-platform/instagram-graph-api/reference/error-codes), [business login](https://developers.facebook.com/docs/instagram-platform/instagram-api-with-instagram-login/business-login), [content publishing](https://developers.facebook.com/docs/instagram-platform/content-publishing/). Checked 2026-11-29.

## Sign-in (Connect)

| Symptom | Meaning | What to do |
|---|---|---|
| "Matching code was not found or was already used" | The code was used twice or is over 1 hour old | Run Connect again. Relay: strip a trailing `#_` from the code. |
| redirect_uri rejected | The redirect does not exactly match a saved OAuth Redirect URI, or it differs between authorize and exchange | DeloresAI: compare with the App Dashboard list, including any trailing slash |
| The consent page refuses the account, or the account can't be used | The account is personal, or the app is not reviewed and the account is not a tester | Switch to Creator or Business (`playbook.md` step 5). Before review, ask DeloresAI to add the account as a tester. |
| Refresh fails | The token is under 24 h old, already expired (over 60 days), or `instagram_business_basic` was not granted | Under 24 h: wait. Expired: Connect again. |
| Old scope names fail | `business_basic` etc. stopped working on 2025-01-27 | Use the `instagram_business_*` names |

## Publishing

| Code / subcode | Meaning | What to do |
|---|---|---|
| 9007 / 2207027 | Media not ready | Poll the container until `status_code` is FINISHED, then publish |
| 9 / 2207042 | Daily publishing limit reached | Stop; check `content_publishing_limit`; try after the 24-hour window |
| 352 / 2207026 | Unsupported video format | Re-export as MP4 (H.264 or HEVC, AAC); see the specs in facts |
| 9004 / 2207052 | Instagram could not fetch the `video_url` | The URL must be public https and reachable when the container is created |
| -2 / 2207003 | Media download timed out | Retry; check host speed |
| -2 / 2207020 | Media expired | Create a new container |
| 24 / 2207008 | Container missing or expired | Retry once or twice after 30 s to 2 min, then create a new container |
| 24 / 2207006 | Media not found (permission or expired token) | Check the token; create a new container |
| -1 / 2207001, 2207032, 2207053 | Server, creation or unknown upload error | Create a new container and retry later |
| 25 / 2207050 | Account inactive, checkpointed or restricted | **[you]** Open the Instagram app and complete what it asks |
| 4 / 2207051 | Flagged as spam | Slow down; the user can appeal in Instagram |
| 1 / 2207057 | Thumbnail offset outside the video | Use a `thumb_offset` in ms within the video length |
| `status_code` EXPIRED | Not published within 24 h | Create a new container |
| `status_code` ERROR | Processing failed; `status` holds a subcode | Look up the subcode above |
| Publishing blocked for a Page-linked account | Page Publishing Authorization pending | **[you]** Complete PPA in Facebook |
| rupload refuses an Instagram Login token (to be tested) | Resumable upload is documented only for Facebook Login | Fall back to `video_url`; record what was observed and file a drift report |

# TikTok: errors and fixes

Sources: [Direct Post](https://developers.tiktok.com/docs/en/content-posting-api-reference-direct-post), [Upload](https://developers.tiktok.com/docs/en/content-posting-api-reference-upload-video), [status](https://developers.tiktok.com/doc/content-posting-api-reference-get-video-status), [error handling](https://developers.tiktok.com/doc/tiktok-api-v2-error-handling). Checked 2026-11-29.

TikTok's pages disagree on some details:
- The posting pages say `invalid_param`; the general error page says `invalid_params`.
- Some pages nest `code`, `message` and `log_id` in an `error` object; others put them at the top level.

Parse both forms.

| Error | HTTP | Meaning | What to do |
|---|---|---|---|
| `access_token_invalid` | 401 | Token expired or revoked | Refresh through the relay; if that fails, **[you]** Connect again |
| `scope_not_authorized` | 401 | The user didn't grant the scope (for example `video.publish`) | Connect again and keep that permission on |
| `scope_permission_missed` | 400 | The app lacks the scope | DeloresAI: get the scope approved |
| `rate_limit_exceeded` | 429 | Over the per-minute limit (init 6/min, status 30/min) | Wait a minute and retry |
| `unaudited_client_can_only_post_to_private_accounts` | 403 | Direct Post before the audit, to a public account | Use Upload mode, or wait for the audit |
| `reached_active_user_cap` | 403 | The app's daily cap of posting creators is reached | Try tomorrow; DeloresAI: raise estimates in the audit |
| `spam_risk_too_many_posts` | 403 | The account hit its daily post cap (about 15 a day across all apps) | Try tomorrow |
| `spam_risk_too_many_pending_share` | (not stated) | 5 unposted inbox uploads in 24 hours | **[you]** Post or delete pending drafts in TikTok, then wait |
| `spam_risk_user_banned_from_posting` | 403 | The account is blocked from posting | **[you]** Check the TikTok app |
| `privacy_level_option_mismatch` | 403 | The privacy choice isn't one the account offers | Re-read creator info and choose again |
| `url_ownership_unverified` | 403 | `PULL_FROM_URL` from a domain that isn't verified | Use `FILE_UPLOAD` |
| `invalid_param` / `invalid_params` | 400 | A bad request field (for example chunk math) | Check `video_size`, `chunk_size` and `total_chunk_count` rules |
| 403 on chunk PUT | 403 | `upload_url` expired after 1 hour | Start a new init |
| FAILED: `file_format_check_failed` | - | Wrong container or codec | Re-export as MP4 (H.264) |
| FAILED: `duration_check_failed` | - | Longer than the account's limit | Trim; check `max_video_post_duration_sec` |
| FAILED: `frame_rate_check_failed` / `picture_size_check_failed` | - | Outside 23-60 fps or 360-4096 px | Re-export |
| FAILED: `publish_cancelled`, `auth_removed` | - | The user cancelled or removed the app | Ask the user; Connect again if needed |
| FAILED: `internal` | - | TikTok-side error | Retry later |
| 5xx | 5xx | Server error | Retry with backoff |

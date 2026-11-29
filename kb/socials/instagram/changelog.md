# Instagram KB changelog

## 2026-11-29: first version (kb 1)

Every fact was verified against Meta's live developer docs and the Instagram Help Center. Changes from the earlier plan (`docs/SOCIAL-SETUP.md` §6):

- **Resumable upload.** Meta now documents resumable upload (`upload_type=resumable`, `rupload.facebook.com`) only for Facebook Login. For Instagram Login, the documented Reel route is `video_url`, a public URL that Meta fetches. Resumable upload with an Instagram Login token is untested. [content publishing](https://developers.facebook.com/docs/instagram-platform/content-publishing/), [resumable uploads](https://developers.facebook.com/docs/instagram-platform/content-publishing/resumable-uploads/)
- **Daily cap.** The plan said "about 100 posts a day"; Meta's docs say 100 in one place and 50 in another. The app should read `content_publishing_limit`. [limit reference](https://developers.facebook.com/docs/instagram-platform/instagram-graph-api/reference/ig-user/content_publishing_limit)
- **Refresh.** Refreshing needs no app secret, so the app can refresh by itself. Only the first code exchange and the long-lived exchange need the relay. [refresh](https://developers.facebook.com/docs/instagram-platform/reference/refresh_access_token)
- **Graph API version.** The current version is v27.0 (released 2026-11-04). [changelog](https://developers.facebook.com/docs/graph-api/changelog)
- **Reels and `media_product_type`.** A Reel comes back as `media_type` VIDEO. `media_product_type` is marked Facebook Login only. [IG Media](https://developers.facebook.com/docs/instagram-platform/reference/instagram-media)
- **Instagram changelog items worth knowing.** `enable_fb_login` OAuth parameter (2026-02-06); `is_ai_generated` (2026-06-22); `media_url` may be omitted for licensed audio (2026-07-30); `trial_params` for trial reels (2025-12-03). [Instagram changelog](https://developers.facebook.com/docs/instagram-platform/changelog)

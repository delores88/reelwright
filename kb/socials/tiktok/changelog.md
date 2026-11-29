# TikTok KB changelog

## 2026-11-29: first version (kb 1)

All facts were verified against TikTok's live developer docs and Help Center. Changes from the earlier plan (`docs/SOCIAL-SETUP.md` §6):

- **Unaudited Direct Post is confirmed, and stricter than the plan said.** At most 5 users per 24 hours, the account must be private, and posts are SELF_ONLY only. Public accounts are refused. [content sharing guidelines](https://developers.tiktok.com/doc/content-sharing-guidelines)
- **Upload to inbox before the audit is plausible but undocumented.** The Upload pages state no audit restriction. App review for `video.upload` is still required. The inbox is capped at 5 pending drafts per user per day. [Upload reference](https://developers.tiktok.com/docs/en/content-posting-api-reference-upload-video)
- **Daily caps.** About 15 Direct Posts per creator per day, shared across apps, plus a per-app cap on active creators.
- **The relay is confirmed, and is needed for every refresh, not only Connect.** `client_secret` is required for exchange, refresh and revoke, even on desktop. [token management](https://developers.tiktok.com/doc/oauth-user-access-token-management)
- **Token lifetimes conflict in TikTok's docs.** The prose says 2 h and 180 d; an example shows 24 h and 365 d.
- **Desktop PKCE uses a hex SHA-256 challenge.** [Login Kit for Desktop](https://developers.tiktok.com/docs/en/login-kit-desktop)
- **Help Center links moved.** support.tiktok.com links now redirect to tiktok.com/support/faq_detail pages. The Business account path is now Settings and privacy > Account > Business verification.

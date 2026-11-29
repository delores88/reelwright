# YouTube KB changelog

## 2026-11-29: first version (kb 1)

All facts were verified against Google's live docs. Changes from the earlier plan (`docs/SOCIAL-SETUP.md` §6):

- **Private-until-audit is gone.** Since 2026-11-02, uploads from unverified API projects are no longer restricted to private. [revision history](https://developers.google.com/youtube/v3/revision_history), [videos.insert](https://developers.google.com/youtube/v3/docs/videos/insert)
- **Quota.** The plan said "about 6 uploads a day for all users together". The real figure is now 100 uploads a day per project:
  - an upload cost about 1600 units until 2025-12-04, then about 100 units;
  - since 2026-06-01, `videos.insert` has its own bucket of 100 calls a day at 1 unit each.

  [quota costs](https://developers.google.com/youtube/v3/determine_quota_cost)
- **Audit.** The audit is now needed only for quota above the default, not for public uploads. [audits](https://developers.google.com/youtube/v3/guides/quota_and_compliance_audits)
- **Unverified OAuth apps.** The plan's "warning, 100-user cap" is confirmed. The cap counts new users in total. Testing status adds 7-day token expiry. [unverified apps](https://support.google.com/cloud/answer/7454865), [publishing status](https://support.google.com/cloud/answer/15549945)
- **Other 2026 API changes:**
  - Thumbnails can be up to 50 MB (2026-09-14).
  - Shorts can get custom thumbnails (2026-11-03).
  - Made-for-kids fields change only when sent (2026-10-15).
  - `hasPaidProductPlacement` no longer defaults to false (2026-11-16).

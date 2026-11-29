# LinkedIn: errors and fixes

Sources: [authorization code flow](https://learn.microsoft.com/en-us/linkedin/shared/authentication/authorization-code-flow), [error handling](https://learn.microsoft.com/en-us/linkedin/shared/api-guide/concepts/error-handling), [error responses](https://learn.microsoft.com/en-us/linkedin/marketing/error-responses), [Videos API](https://learn.microsoft.com/en-us/linkedin/marketing/community-management/shares/videos-api), [Posts API](https://learn.microsoft.com/en-us/linkedin/marketing/community-management/shares/posts-api). Checked 2026-11-29.

## Sign-in

| Error | Meaning | What to do |
|---|---|---|
| 401 "Redirect_uri doesn't match" | The redirect isn't registered on the Auth tab | DeloresAI: add the exact URL (https, absolute, no `#`) |
| 401 "Client_id doesn't match" / "Invalid scope" | Wrong client, or a scope the app doesn't have | Check the client ID and the products enabled |
| `unauthorized_scope_error` | A scope that isn't shown on the app's Auth tab was requested | Request only enabled scopes |
| 400 `invalid_redirect_uri` "...does not match authorization code. Or authorization code expired" | The code is over 30 minutes old, was reused, or the redirect or verifier differs | Run Connect again |
| 400 missing `client_secret` | The standard flow was used without a secret | Exchange through the relay |
| `user_cancelled_login` / `user_cancelled_authorize` | The member cancelled | Ask whether to try again |
| "Open ID permission is not supported for PKCE flows" (observed 2026-11-28) | `openid` was requested on native PKCE | Use the standard flow, or drop OpenID scopes on PKCE |

## API

| Error | HTTP | Meaning | What to do |
|---|---|---|---|
| `EMPTY_ACCESS_TOKEN`, invalid, expired or revoked token | 401 | Token missing or no longer valid (60 days, or the member removed the app) | **[you]** Reconnect |
| `ACCESS_DENIED` | 403 | Missing scope or Page role | Check `w_member_social`; for Pages, the member's admin role |
| "Accessing this video resource is forbidden" | 403 | The video owner isn't the caller | Initialize with the connected member's `urn:li:person` |
| `VERSION_MISSING` | 400 | No `Linkedin-Version` header | Send `Linkedin-Version: YYYYMM` |
| `NONEXISTENT_VERSION` "Requested version ... is not active" | 426 | Version sunset | Move to an active version (202601-202611 today) |
| `TOO_MANY_REQUESTS` | 429 | Daily per-app or per-member limit (resets midnight UTC) | Wait; check the Analytics tab |
| `EXPIRED_UPLOAD_URL` | 400 (401 on the PUT) | Upload URLs expired | Initialize again |
| `MEDIA_ASSET_WAITING_UPLOAD` | 400 | Posted before the upload finished | Finalize, then poll for AVAILABLE |
| `PROCESSING_FAILED` / `MEDIA_ASSET_PROCESSING_FAILED` | 400 | LinkedIn couldn't process the video | Re-export MP4 within 3 s-30 min and up to 500 MB, then retry |
| `UNPROCESSABLE_ENTITY` | 422 | Invalid post body | Check the author URN, commentary escaping and the media ID |
| `MISSING_FIELD`, `INVALID_URN_TYPE`, `FIELD_LENGTH_TOO_LONG` | 400 | Bad request fields | Fix the body |

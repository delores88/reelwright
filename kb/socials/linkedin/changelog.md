# LinkedIn KB changelog

## 2026-11-29: first version (kb 1)

All facts were verified against LinkedIn's live docs. Changes and clarifications compared with the earlier plan (`docs/SOCIAL-SETUP.md` §6):

- **Token about 60 days: confirmed.** Self-serve apps get no refresh tokens; renewal means running the browser flow again. [auth code flow](https://learn.microsoft.com/en-us/linkedin/shared/authentication/authorization-code-flow), [refresh tokens](https://learn.microsoft.com/en-us/linkedin/shared/authentication/programmatic-refresh-tokens)
- **Native PKCE is not self-serve.** The docs say to contact "your point of contact at LinkedIn", and there is no public form. Reelwright's 2026-11-28 test also saw OpenID refused on PKCE. Treat the relay as the plan. [native flow](https://learn.microsoft.com/en-us/linkedin/shared/authentication/authorization-code-flow-native)
- **Page posting is a bigger step than the plan said.** It needs a separate app with only the Community Management API, a registered company, a verified business email, Page super admin verification and review. The Development tier allows 100 calls per member a day. [CM review](https://learn.microsoft.com/en-us/linkedin/marketing/community-management-app-review)
- **Videos then Posts sequence: confirmed.** It requires `Linkedin-Version` (202611 is newest). A sunset version returns 426, not 422. [versions](https://learn.microsoft.com/en-us/linkedin/marketing/integrations/migrations), [error responses](https://learn.microsoft.com/en-us/linkedin/marketing/error-responses)
- **Doc conflicts:**
  - API video size: 500 MB in the specs, 5 GB in the field description.
  - Redirect URLs: the docs say https, but LinkedIn's own sample uses http://localhost.

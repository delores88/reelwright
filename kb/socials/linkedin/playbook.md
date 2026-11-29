# LinkedIn: guided setup

Verified 2026-11-29 against LinkedIn's live docs (learn.microsoft.com and linkedin.com/help). Facts and sources: `facts.json`. Treat the live site as the truth when it differs, and file a drift report.

Tags: **[agent]** Claude or Codex does it. **[you]** only the user can do it. **[app]** Reelwright does it itself.

## Before you start

- Current releases use **guided export** for LinkedIn. Direct posting waits for a working desktop sign-in:
  - Native PKCE needs LinkedIn to enable it, and it refused OpenID scopes in testing.
  - The standard flow needs DeloresAI's relay.
- Use `manual.md` until `platform_status("linkedin")` reports that Connect is available.
- Posting goes to the member's **own profile**. Company Page posting needs a separate, LinkedIn-approved app (see the developer section). It is not offered yet.

## Steps

1. **[agent]** Ask which LinkedIn account to post from. A personal profile is all that's needed: no developer app, no Page.
2. **[app]** Run Connect (`connect_start("linkedin")`). The browser opens LinkedIn's consent page.
   - **[you]** Sign in, including any 2FA or CAPTCHA. Review the permissions and click **Allow**.
   - **[app]** The relay swaps the code for a 60-day token; the app stores it in Windows Credential Manager.
3. **[agent]** Check `platform_status("linkedin")`: Connected, member name, expiry about 60 days away.
4. **[you]** Optional test post: choose the audience. **[app]** `test_post`. **[agent]** Share the post link.

## After setup

- LinkedIn gives self-serve apps no refresh tokens. Before the 60 days end, **[app]** shows "Reconnect LinkedIn".
  - **[you]** Click it. If you are still signed in to LinkedIn and the token hasn't expired, LinkedIn skips the consent screen.
- **[app]** Sends `Linkedin-Version` (currently 202611) and moves to a newer version at least once a year. Versions sunset after about 12 months.

## Company Page posting (only if DeloresAI enables it)

1. **[agent]** Confirm the member's Page role. In the Page's admin view, **Settings** > **Manage admins**. Posting needs Super admin or Content admin, or Sponsored content poster for ads.
   - **[you]** If they don't have a role, ask a Page admin to add them.
2. **[app]** Connect with the Page-posting app (a separate client). **[you]** Allow.

## Developer side (DeloresAI, done once)

1. App at linkedin.com/developers, associated with the DeloresAI LinkedIn Page. The Page super admin verifies it: **Settings** > **Verify** > **Generate URL**.
2. Products tab: **Share on LinkedIn** (`w_member_social`) and **Sign In with LinkedIn using OpenID Connect** (`openid profile email`). Both are self-serve.
3. Auth tab: add the relay's **https** redirect URL. Keep the client secret only on the relay.
4. Optional: native PKCE can only be requested through a LinkedIn contact; there is no public form. Even if enabled, the 2026-11-28 test showed OpenID scopes are refused on PKCE. Treat it as a long shot, not the plan.
5. Page posting: a **separate** app with only the Community Management API. It needs a registered company, a verified business email, Page super admin verification and LinkedIn review. The Development tier allows 100 calls per member a day; Standard needs another review.

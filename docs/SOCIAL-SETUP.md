# Socials setup: plan

**Status:** phases 2 to 4 built on `feat/socials-view` (2026-11-29): the Socials view, setup chats and the setup MCP tools (see §1). The knowledge base (phase 1) is written separately; relay, platform reviews and Instagram/TikTok posting are not built. Written 2026-11-29. Its platform facts come from provider documentation as of mid-2026; they have **not** been re-verified. Phase 1 below re-verifies every one before any code depends on it.

**Goal:** a user connects LinkedIn, YouTube, Instagram and TikTok once and never thinks about developer portals. After that, Claude or Codex in Reelwright can post an approved film when asked. Setup happens in a dedicated **Socials** view:
- a guided checklist per platform;
- a knowledge base kept current;
- its own full-power Claude Code and Codex chats, separate from the film chats.

## 1. What exists today

| Piece | Today | Where |
|---|---|---|
| Socials view | `ui.view === "socials"`: View > Socials (Ctrl+4), Tools > Socials and accounts, and every Connect, Fix or account link. Two panes, no sidebar. Left: YouTube, LinkedIn, Instagram, TikTok as Connected (account, sign-in expiry), Needs action, Not set up or Export only; the selected platform's accounts with Connect and Disconnect; items stored during setup, with Delete. Right: three tabs on every platform in every state: **Do it myself** (`manual.md`), **Why it works this way** (`explainer.md`), **Guided setup** (the playbook's checklist and a setup chat). Platforms without direct posting open on Do it myself; the others on Guided setup, with a link to the manual steps. "Your turn" cards show above the tabs. The modal Accounts dialog is gone. | `app/src/socials/Socials.tsx`, `app/src/state/socials.ts`, `app/src/state/socialsNav.ts`, `app/src/styles/socials.css` |
| One account store | The view's status, Connect and Disconnect use the publishing rows and accounts Publish already reads (`studio/Publish.tsx` `pub`, `publish_platforms`, `publish_accounts`, `publish_connect`, `publish_disconnect`). Nothing keeps a second copy. | `app/src/state/socials.ts` `statusOf` |
| Publish tie-in | Each chosen destination names the account it posts through, with Connect, Fix or Change in Socials (opens Socials on that platform). Review and connect cards have "How to post this by hand"; export cards "Do it myself" (the platform's manual guide). Posting is unchanged. | `app/src/studio/Publish.tsx` |
| Knowledge base at run time | `kb/socials` is read from disk on each view (`RW_SOCIALS_KB`, else the nearest `kb/socials` above the app). A missing guide shows "Guide coming soon" (manual, explainer) or "No guide yet" (playbook). Checklist steps are the playbook's list items or step headings, tagged agent, you or app; progress is in `Setup\checklist.json`. Shipping the KB as a component (§4) is not built: an installed app finds no KB yet. | `crates/rw-studio/src/socials.rs` |
| Setup chats | Same native harness, turn record, model selector, Auto / Manual, Stop, resume and attachments as film chats (never Bypass, §7), in a store of their own: `%LOCALAPPDATA%\Reelwright\Setup\chats.json`, and per chat `Setup\<id>\` (README.md brief, read-only `kb\` copy refreshed each message, `work\`, turn record in `.chat\`). Listed, opened, renamed and archived only in Socials; Library, Studio and Navigator read film folders and `film-sessions` journals only. "Set up <platform>" starts a chat briefed from the playbook; "Ask about setup" a blank one. Setup chats always use the one-shot runner (no live Remote Control session). | `crates/rw-studio/src/socials.rs`, `crates/rw-studio/src/harness.rs` (`Place`, `run`), `app/src/socials/SetupChat.tsx`, `app/src/state/setup.ts` |
| Browser control | Claude setup chats run with `--chrome` (Claude in Chrome) instead of `--no-chrome`, plus WebFetch and WebSearch; film chats keep `--no-chrome`. Claude Code's computer-use MCP is macOS-only in the CLI, so it is not used. Claude Code's docs do not say whether `--chrome` works in print mode (`-p`, stream-json) or under `--strict-mcp-config`: **verify on a PC with the Chrome extension before relying on it.** Without it, the agent falls back to handoff cards. Codex keeps its own tools. | `crates/rw-agents/src/harness` (`--kind setup`) |
| Setup MCP tools | `rw-agent-mcp mcp --setup-channel DIR` serves `kb_index`, `kb_read`, `kb_search` (all KB files, manual and explainer included), `platform_status`, `checklist_set`, `handoff`, `connect_start`, `secret_capture_clipboard`, `secret_prompt` and `kb_report_drift` to setup chats only (film roles never get them; setup chats get no film tools). The app answers each call through the channel while the message runs; only requests carrying the message's token are answered (§7). `connect_start` runs the existing Connect after the user's Confirm; the token is never returned. Drift reports go to `Setup\<id>\drift\`. | `crates/rw-agents/mcp-sdk/src/setup_tools.rs`, `crates/rw-studio/src/setup_tools.rs`, `app/src-tauri/src/socials.rs` |
| Setup secrets | `secret_capture_clipboard` reads the clipboard in the app, checks it against the app's own format for that platform and kind, stores through `vault.rs` and clears the clipboard; a mismatch stores nothing and gets one generic refusal (§7). App registrations go to `Reelwright/build/<platform>-client-secret` (UserName = public app ID, UTF-16LE like the sign-in reads); other kinds to `DeloresAI/Reelwright/Publishing/v1/setup-<platform>-<kind>`; account tokens only through Connect (grant keys). `secret_prompt` uses the app's own masked dialog. Tools answer with the stored item's name only; stored values and account sign-ins are redacted from turn records, events and tool answers (§7). | `crates/rw-studio/src/setup_tools.rs`, `crates/rw-publish/src/vault.rs` |
| App views | `studio`, `library`, `machines`, `socials` | `app/src/state/ui.ts` (`View`) |
| YouTube | Connect and upload work: Google installed-app OAuth, desktop secret in Windows Credential Manager | `crates/rw-publish` (`oauth.rs`, `vault.rs`) |
| LinkedIn | Upload, finalize and post code exists. Native PKCE was refused by LinkedIn on 2026-11-28, so releases ship **guided export**. A local-only standard sign-in (client secret in Credential Manager) is on a development branch. | `crates/rw-publish`, `spikes/linkedin/RESULT.md` |
| Instagram, TikTok | No route; export only | - |
| Secret storage | Windows Credential Manager through `vault.rs`: per-user, DPAPI-protected | `crates/rw-publish/src/vault.rs` |
| Film chats | The native harness: full Claude Code and Codex tools in the film folder, managed in Library and Studio | `crates/rw-agents/src/harness`, `crates/rw-studio/src/harness.rs` |
| Agent tools | `rw-agent-mcp` serves the film and Director tools, and (setup role) the setup tools | `crates/rw-agents/mcp-sdk` |

**Not built yet:** `secret_use_by_codex` (§5, §7). TODO: add it behind the one-time per-platform consent and the per-use card in §7, Codex only, releasing one stored value into one Codex turn and logging the use. Also not built: `test_post`, the KB component, the relay, and the "Waiting on DeloresAI" label (the view shows it as Export only with a line saying the platform's approval is pending).

## 2. What the user sees: the Socials view

Add a fourth top-level view, `ui.view === "socials"`, opened from the title bar and from every "Connect" link. The modal Accounts dialog retires; Publish links to this view instead.

The layout follows the house shell: title bar and status bar, no sidebar, the same light and charcoal themes.

```
┌ Socials ───────────────────────────────────────────────────────────────┐
│ Platforms                     │ Setup chat (Claude ▾ | Codex ▾)        │
│ ● YouTube    Connected · Alex │  ...the agent's steps, live...         │
│ ◐ Instagram  Needs Creator acct│  ┌ Your turn ───────────────────────┐ │
│ ○ TikTok     Not set up        │  │ Type your Instagram password in  │ │
│ ● LinkedIn   Connected · 58 d  │  │ the browser window, then press   │ │
│                               │  │ Done. Reelwright can't see it.   │ │
│ Checklist: Instagram          │  └──────────────────────[Done]──────┘ │
│ ✓ Account exists              │                                        │
│ ✓ Professional (Creator)      │  Composer + model selector + uploads   │
│ ▢ Connect (Allow)             │                                        │
│ ▢ Test post (optional)        │  Setup chats: Instagram · TikTok · +   │
│ Knowledge verified 2026-12-01 │                                        │
└───────────────────────────────┴────────────────────────────────────────┘
```

- **Platform list:** each platform shows its state:
  - Connected (account name, token expiry);
  - Needs action (one plain line);
  - Not set up;
  - Waiting on DeloresAI (the platform's app review is pending; see §6).
- **Checklist:** the steps for the selected platform, read from the knowledge base (§4). Each step is marked **agent**, **you** or **app**:
  - agent: Claude or Codex does it;
  - you: needs the user (password, code, CAPTCHA, a decision);
  - app: Reelwright does it itself (OAuth, secret capture).
- **"Your turn" cards:** a handoff the agent raises. It says exactly what to do and where, has one Done button, and never collects a secret in the chat.
- **Setup chats** (§3) live only in this view.
- **Disconnect** per platform removes its tokens and secrets from Credential Manager and says so.

## 3. Setup chats: full power, kept separate

**What a setup chat is:** the same native harness as film chats, with full Claude Code or Codex tools (shell, files, browser, computer use where the provider has it), plus the setup MCP tools (§5).

**Where it runs:** a dedicated workspace, not a film folder: `%LOCALAPPDATA%\Reelwright\Setup\<chat-id>\`. It holds:
- a read-only copy of the knowledge base;
- `work/` scratch;
- a `README.md` brief.

**Scoping:** setup chats appear, open, rename and archive **only in the Socials view**. Library, Studio and Navigator list film chats only. A setup chat can't see film folders unless the user attaches a file. Film chats get no setup tools.

**Store:** a separate store (`Setup\chats.json`) using the same record format as `rw_studio::harness` turns, so the turn UI, Auto and Manual modes, Stop and resume all work unchanged. Setup chats have no Bypass (§7).

**Starting a chat:**
- "Set up Instagram" opens a chat pre-briefed from that platform's playbook.
- "Ask about setup" opens a blank one.
- The user picks Claude or Codex and the model, as in the edit chats.

**Browser:**
- **Claude:** the session gets Claude Code's browser integration (currently disabled in film chats by `--no-chrome`) or a computer-use MCP. Setup needs one of them.
- **Codex:** its own browser and computer-use tools.

The agent works in the user's normal browser, which is usually already signed in. Most setups then need no password at all.

**Provider rules differ, and the playbooks must say so:**
- **Claude** will:
  - navigate, fill in non-secret fields and create accounts with the user's go-ahead;
  - click a site's Copy button.

  Claude will **not**:
  - type passwords, keys or tokens;
  - read back what the user typed;
  - get past CAPTCHAs or 2FA.

  Those become **you** steps.
- **Codex** has created accounts, set passwords, signed in and cleared CAPTCHAs for the owner. Reelwright still defaults those steps to **you**. A per-step "Let Codex do this" option exists only with the consent wording in §7.

## 4. Knowledge base: current, and readable by both agents

**Location:** `kb/socials/` in the repo, shipped to users as a signed **component** through the existing component manager (`rw-components`, vendor manifest). It can then update without an app release; the app shows the version and "verified on" date.

```
kb/socials/
  index.json                 platforms, versions, verified_at, sources
  <platform>/
    facts.json               machine-readable rules, each with source URL and verified_at
    playbook.md              the guided setup, step by step, each step tagged agent | you | app
    ui-notes.md              where things are on the provider's site today (labels, menus), with dates
    errors.md                known failure messages and what to do
    changelog.md             what changed, when, and the source
```

**What a fact looks like:**

```json
{ "id": "instagram.account_type", "value": "Professional (Creator or Business) required for API publishing",
  "source": "https://developers.facebook.com/docs/instagram-platform/...", "verified_at": "2026-12-01",
  "confidence": "documented" }
```

`confidence` is either `documented` (the provider says so) or `observed` (seen during a real setup).

**Keeping it current:**
1. **Scheduled check (monthly, and before each release):**
   - An agent re-reads every `source` and diffs the facts.
   - It opens a PR with changes, each with a quote-free summary and link.
   - A human approves the PR; the component then publishes.
2. **Drift reports from real setups:**
   - When a setup chat finds the site differs from `ui-notes.md` (a moved button, a new screen) or hits an unknown error, it writes a structured drift report through `kb_report_drift`.
   - Reports, with no personal data, feed the next update.
3. **Staleness guard:**
   - If a platform's `verified_at` is more than 45 days old, the checklist shows "Instructions may be out of date". The agent is told to check the live docs first.
   - Agents always treat the KB as a starting point and the live site as the truth.

**How agents find it:** the setup chat's brief points at `kb/socials/index.json`. The MCP `kb_*` tools (§5) return the right playbook for the platform and the user's state. So Claude Code and Codex start a setup already knowing the steps.

## 5. Setup MCP tools (`rw-agent-mcp`, setup chats only)

| Tool | Purpose | Secrets? |
|---|---|---|
| `kb_index`, `kb_read(platform, file)`, `kb_search(q)` | Read the knowledge base | No |
| `platform_status(platform)` | Connected? Which account, token expiry, missing steps | Names only, never values |
| `checklist_set(platform, step, state, note)` | Tick steps in the view | No |
| `handoff(platform, step, instructions, wait=true)` | Show a "Your turn" card and wait for Done or Cancel | No |
| `connect_start(platform)` | Start the app-owned OAuth (§6). The app opens the consent page and stores the token itself. | Token never returned to the agent |
| `secret_capture_clipboard(platform, kind, public_id)` | After the agent clicks a site's Copy: the app reads the clipboard, checks it against its own format for that kind of key, stores it in Credential Manager and clears the clipboard | Value never returned to the agent |
| `secret_prompt(platform, kind, purpose)` | The app shows its own secure dialog (masked) to the user. For example "choose a password for your new account": stored, then the user pastes it on the site or their password manager fills it in. | Value never returned |
| `secret_use_by_codex(platform, kind)` | Codex only, behind §7 consent: releases one stored value into the Codex turn for one step, and logs the use | Yes, by explicit per-use consent |
| `test_post(platform, film, text, audience)` | Optional, with its own approval card: posts one approved film, as Publish does | No |
| `kb_report_drift(platform, step, observed)` | Record a site change for the KB | No personal data |

All secret tools write through `vault.rs`. Logs and turn records redact anything stored.

## 6. Per-platform plan (facts to verify in phase 1)

Each platform has two sides. The **DeloresAI side** is done once by the owner: app registrations, reviews and the relay. The **user side** is the guided checklist.

**The DeloresAI sign-in relay:** a small service on deloresai.com holds the app secrets for providers whose token exchange needs one (LinkedIn, Instagram, TikTok).
- It exchanges the one-time code for a token and hands the token straight back to the user's app (loopback or deep link, with state checks).
- It stores no tokens and no user data.
- Deployment goes through the Marketplace owner chat, never directly.

### LinkedIn

| | |
|---|---|
| User side | Connect, then Allow. No developer app, no Page. |
| DeloresAI side | The relay (standard 3-legged flow with secret), registered redirect URL. Optional: ask LinkedIn to enable native PKCE (then no relay). Posting **as a Company Page** needs the Community Management API (`w_organization_social`), which requires LinkedIn review. |
| Posting | Videos API (initialize, upload, finalize, status), then Posts API, as already coded |
| Limits | Token about 60 days; reconnect prompt before expiry |
| Guided steps | Usually none. Only if the user wants Page posting: an agent step to confirm their Page admin role, once DeloresAI has the review. |

### YouTube

| | |
|---|---|
| User side | Connect, then Allow (works today) |
| DeloresAI side | **Google OAuth verification** for the upload scope: unverified apps show a warning and cap users at 100. **YouTube API audit**: until it passes, API uploads are forced private, and the shared quota allows about 6 uploads a day **for all users together**. File both early. No relay needed (installed-app flow). |
| Posting | Already built |
| Guided steps | If the account has no channel, an agent step creates the channel on youtube.com, with a **you** step for any sign-in. Phone verification for long uploads is a **you** step. |

### Instagram

| | |
|---|---|
| User side | **The account must be Professional (Creator or Business).** Then Connect, then Allow (Instagram Login). |
| DeloresAI side | A Meta app with the Instagram API (Instagram Login) and the content-publishing permission. **App Review plus Business Verification** of DeloresAI, often weeks. Until then only accounts added as testers can connect. The relay is needed. |
| Posting | Create a Reel container (resumable upload or a public URL), wait for it to finish, then publish. About 100 API posts per account per day. |
| Guided steps (the main use of the assistant) | 1. Agent opens Instagram settings in the user's browser (**you** sign in if needed). 2. Agent walks Settings to the account type and switches it to Creator (the user confirms the category). 3. Agent returns to the view; the app runs Connect. 4. Optional test post. Today's account-type labels belong in `ui-notes.md`. |

### TikTok

| | |
|---|---|
| User side | Connect, then Allow (Login Kit) |
| DeloresAI side | A TikTok developer app with Login Kit and the Content Posting API. **Audit before Direct Post can be public**; unaudited, direct posts are "only me" and limited. The relay is needed. |
| Posting | **Version 1: "Upload"**. The video goes to the user's TikTok inbox and they tap Post in TikTok; this works without the audit. **Version 2: Direct Post** after the audit. Small per-creator daily caps. |
| Guided steps | Usually none. If the account is new, a **you** step handles phone or email verification in TikTok's app. |

## 7. Credentials, consent and privacy

- **Where secrets live:** Windows Credential Manager on the user's PC only, through `vault.rs`. Never in project files, logs, board messages, crash reports, or on a DeloresAI server.
- **What's stored:**
  - **OAuth tokens** (from Connect);
  - **keys created during setup** (`secret_capture_clipboard`);
  - **passwords**, optional and only if the user chooses, through `secret_prompt`.
  - The view lists every stored item by name and date, with Delete.
- **Passwords and the AIs:**
  - Claude never receives one.
  - Codex receives one only through `secret_use_by_codex`, after a one-time consent per platform: "Codex will use your <platform> password for this step. It is sent to OpenAI as part of the Codex session." Plus a per-use confirmation card.
  - Default off.
- **CAPTCHAs and 2FA** are **you** steps by default, for both providers. Automating them breaks most platforms' terms and risks the user's account.

### How the setup tools protect secrets (built)

- **Approvals:** setup chats never run in Bypass. The Socials view offers only Auto and Manual, `rw-studio` refuses `bypass` for a setup chat, and the harness refuses `--mode bypass` with `--kind setup` for both providers.
  - **Claude:** every setup chat gets the ask rules for Bash and PowerShell (`--settings {"permissions":{"ask":["Bash","PowerShell"]}}`, as Manual does), so each command shows an approval card whatever allow rules the user's own settings hold. The browser and web tools ask like any other step.
  - **Codex:** setup turns use `approvalPolicy: "untrusted"`, its strictest policy that still runs the setup tools (they are pre-approved per tool). **Known limit:** Codex still runs the read-only commands it trusts itself (`ls`, `cat` and the like) without asking; it asks before everything else. The setup chat shows a one-line note saying so whenever Codex runs it.
- **The setup tools are pre-approved** in the provider; the two that act for the user ask in Reelwright instead, on a **Confirm** card the agent cannot raise itself (its `handoff` cannot set one):
  - `connect_start`: "Reelwright will open <Platform>'s sign-in page. You click Allow." The browser opens only on Confirm.
  - Replacing a stored item: if a capture or prompt targets an app registration or setup secret that already exists, the card names it (an app registration with its public app ID) and nothing is read, shown or replaced unless the user presses Confirm.
- **Clipboard capture:**
  - The expected format is the app's, per platform and kind: a `<platform>.key_format.<kind>` fact with a `format` object (`prefix`, `min_length`, `max_length`, `charset`) in the platform's `facts.json`, else a built-in table: Instagram app secret (32 hex digits), LinkedIn client secret (16 to 128 letters, digits and `-_.=+/`), YouTube client secret (`GOCSPX-` and base64url, 24 to 64 characters), anything else 8 to 256 printable characters. An `expect` from the agent is refused before the clipboard is read.
  - Every check that does not need the clipboard runs first. Every mismatch (no text, wrong length, prefix or characters) gets one and the same refusal, so a refusal says nothing about what the clipboard holds. A refused copy leaves the clipboard as it was (it may be something else the user copied). After three refused copies in one message the clipboard is not read again until the user sends another message.
  - Once a value is accepted, a drop guard clears the clipboard on every path, a failed store included. With Windows clipboard history on (`HKCU\Software\Microsoft\Clipboard\EnableClipboardHistory`), the app deletes the value's entry from history through WinRT (`Clipboard.DeleteItemFromHistory`); if that fails, the tool answer says `may_hold_copy` and a card tells the user to delete it with Win+V.
- **Redaction:** values stored during setup are kept in wiped-on-drop memory and replaced by "[stored secret]" in turn records, events and tool answers. At the start of every setup message the app also reads back every item in `Setup\stored.json` from Credential Manager, and the connected accounts' current access and refresh tokens through the publishing vault (on a side thread, so a running upload never delays the message), so redaction survives a restart.
- **The channel:** each message gets a new channel folder in the user's temp folder with a protected DACL for the current user only, and a random 256-bit token. The app passes the token to the harness in `RW_SETUP_TOKEN`; the harness puts it in rw-agent-mcp's own MCP server environment (Claude's `--mcp-config` `env`, Codex's `mcp_servers.reelwright.env`), never in the AI's shell environment. Every request carries it, and the app drops a request without it, unanswered. The token does appear on the provider process's command line, which other processes of the same Windows user can read; the channel protects against other users and casual drops, not against code already running as the user.
- **Sign-in replies:** LinkedIn and Instagram redirect to `http://localhost:<port>`. Connect listens on both 127.0.0.1 and [::1] on that port and accepts the reply on either; if either address's port is in use (or reserved by Windows), Connect stops with a plain message before anything opens. A PC without IPv6 listens on 127.0.0.1 only. YouTube's redirect names 127.0.0.1 and a random port, so it listens there only.
- **Docs to update when built:** `docs/PRIVACY-REELWRIGHT.md` (what each platform receives, what is stored, how to delete); `docs/LISTING.md` (supported platforms and what posting requires).

## 8. Build order

| Phase | What | Exit test |
|---|---|---|
| 1. Knowledge | Re-verify every fact in §6 against live docs; create `kb/socials/` with sources and dates; ship it as a component | Each platform has `facts.json` and `playbook.md`, all verified this month |
| 2. View | Socials view, platform list, checklist, Disconnect; Accounts dialog retired; Publish links here | YouTube shows Connected and disconnects cleanly |
| 3. Setup chats | Separate store and workspace; Claude and Codex harness with browser; Socials-only management; handoff cards | A blank setup chat answers from the KB and raises a handoff card |
| 4. Setup MCP | The §5 tools; vault capture paths; redaction | A tested clipboard capture stores a fake key and the agent never sees it |
| 5. Relay | The DeloresAI sign-in relay (LinkedIn first) | A clean PC connects LinkedIn with Connect then Allow, no local secret |
| 6. Instagram | Meta app review and verification (DeloresAI side, start in phase 1); Creator-switch playbook; Reel publishing | A tester account goes from personal to connected and posts one approved Reel |
| 7. TikTok | Upload-to-inbox first; Direct Post after the audit | A video arrives in the TikTok inbox from Reelwright |
| 8. YouTube approvals | Google verification and YouTube audit (start in phase 1) | Public uploads and raised quota |

**Start in week 1, because they take weeks:** YouTube audit, Google verification, Meta business verification and app review, the TikTok audit, and the LinkedIn PKCE request.

## 9. Owner decisions

1. Approve the relay on deloresai.com, and who operates it.
2. Whether to offer optional stored passwords at all (§7). The recommendation is yes, opt-in, with Codex use behind per-use consent.
3. Submit the platform reviews in §8 under DeloresAI's business details.
4. Whether Company Page posting (LinkedIn Community Management, Instagram Business) is in scope for the first release.

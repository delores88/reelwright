# Start here: posting your films to social platforms

This folder explains how to get your Reelwright films onto YouTube, LinkedIn, Instagram and TikTok. You can let Reelwright and its assistant do the work, or do every step yourself. Last checked against each platform's own documentation on **2026-11-29**.

## Pick your guide

| Platform | Do it yourself | Why it works this way | Guided setup (for the assistant) |
|---|---|---|---|
| YouTube | [manual](youtube/manual.md) | [explainer](youtube/explainer.md) | [playbook](youtube/playbook.md) |
| LinkedIn | [manual](linkedin/manual.md) | [explainer](linkedin/explainer.md) | [playbook](linkedin/playbook.md) |
| Instagram | [manual](instagram/manual.md) | [explainer](instagram/explainer.md) | [playbook](instagram/playbook.md) |
| TikTok | [manual](tiktok/manual.md) | [explainer](tiktok/explainer.md) | [playbook](tiktok/playbook.md) |

- **Manual:** numbered steps to post a Reelwright export by hand, set up your account, connect Reelwright, and remove its access. It also shows, step by step, what Reelwright does when you click Post, so you can check it or do the same yourself.
- **Explainer:** a 2-3 minute read on Connect, account types, app reviews, limits and what Reelwright stores.
- **Playbook:** the step list the assistant follows. Each step says who does it: the assistant, you, or the app.

## Where things stand today

| Platform | In current Reelwright |
|---|---|
| YouTube | **Connect** and direct upload work. |
| LinkedIn | Reelwright prepares a LinkedIn-ready export; you post it (see the manual). Connect is coming. |
| Instagram | Export, then post by hand. Connect waits on Meta's review of DeloresAI's app. |
| TikTok | Export, then post by hand. Connect will first send videos to your TikTok inbox. |

## Three things that are true everywhere

1. **Reelwright never sees your passwords.** You sign in on the platform's own page.
2. **Your sign-ins stay on your PC.** They are kept in Windows Credential Manager. **Disconnect** removes them.
3. **You can always do it by hand.** Every manual works with no AI and no Connect.

## For developers and agents

- Machine-readable rules with sources: `<platform>/facts.json`. The index and schema are in [index.json](index.json).
- Provider screens and menus: `<platform>/ui-notes.md`. Errors: `<platform>/errors.md`. History: `<platform>/changelog.md`.
- Platforms change often. Treat these files as a starting point and the live site as the truth. Report differences so the next update can fix them.

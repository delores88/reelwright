# TikTok: why it works this way

Checked against TikTok's docs on 2026-11-29.

## What does "Connect" do?

Connect uses **OAuth**, a way for one app to get limited permission from another without your password.

- You sign in on TikTok's own page. Reelwright never sees your password.
- TikTok shows what Reelwright is asking for. You can turn some permissions off.
- TikTok gives Reelwright a short-lived key and a renewal key.
- TikTok's own pages disagree on how long they last. One says 2 hours and 180 days; another example shows 24 hours and 365 days. Reelwright uses whatever TikTok reports.
- The renewal key changes every time it's used, so an old copy is useless.
- Renewing needs a company secret that can't live safely inside a desktop app. So DeloresAI's small sign-in helper does the swap and passes the keys straight back to your PC. It keeps no copy.

## Why does my video land in my inbox instead of posting?

TikTok has two ways for apps to post:

- **Upload:** the app sends a draft to your TikTok inbox, and you post it yourself in TikTok. You stay in control of sounds, edits and who sees it.
- **Direct Post:** the app posts for you. TikTok only allows this fully after it **audits** the app, checking that it follows TikTok's rules.

Before the audit, direct posts can only go to **private** accounts, are visible **only to you**, and only 5 people a day can use them. So Reelwright starts with Upload.

## Why does Reelwright ask so many questions before posting?

TikTok requires it. Apps must show your account name and let you pick who can see the post, with no choice made for you. They must also let you turn comments, duets and stitches on or off, and ask whether the post is promotional. They must show a music-use notice too.

## Are there posting limits?

- About **15 direct posts a day** per account, counted across all apps.
- At most **5 drafts** waiting in your inbox per day.
- Videos up to **10 minutes** and 4 GB through apps. Your account may allow less, often 3 minutes.

## What does Reelwright store, and where?

- Your TikTok keys and account name, in **Windows Credential Manager** on your PC. That is Windows' built-in locked store for sign-ins.
- No password. Nothing in project files, logs or on DeloresAI's servers.
- **Disconnect** deletes them from your PC. To cancel the permission itself, remove Reelwright in TikTok's settings (see `manual.md`).

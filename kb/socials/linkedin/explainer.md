# LinkedIn: why it works this way

Checked against LinkedIn's docs on 2026-11-29.

## What does "Connect" do?

Connect uses **OAuth**, a way for one app to get limited permission from another without your password.

- You sign in on LinkedIn's own page. Reelwright never sees your password.
- LinkedIn asks whether Reelwright may see your name and post for you. You click **Allow**.
- LinkedIn gives Reelwright a key that lasts **60 days**.
- LinkedIn doesn't let ordinary apps renew keys quietly. Every 60 days you click **Reconnect**. If you're still signed in to LinkedIn, it takes a second.

## Why isn't LinkedIn posting built in yet?

LinkedIn's normal sign-in needs a company secret that can't live safely inside a desktop app. LinkedIn has a desktop-friendly sign-in, but:

- LinkedIn only switches it on for an app when asked privately;
- in testing, it refused the "who are you" permission that Reelwright needs.

So DeloresAI plans a small sign-in helper. It swaps your one-time sign-in code for your key and passes the key straight to your PC, keeping no copy. Until then, Reelwright prepares a LinkedIn-ready file and you post it yourself.

## Why only my profile, not my company Page?

Posting as a company Page uses a different LinkedIn product:

- LinkedIn only gives it to registered companies;
- it needs a separate app;
- LinkedIn must review it;
- a Page super admin must approve it.

Posting to your own profile needs none of that.

## Are there posting limits?

LinkedIn limits how many requests each app and each member can make in a day, resetting at midnight UTC. LinkedIn doesn't publish the exact numbers. Videos posted through apps can be 3 seconds to 30 minutes and up to 500 MB. Posted by hand, they can be up to 15 minutes and 5 GB.

## What does Reelwright store, and where?

- Your LinkedIn key and name, in **Windows Credential Manager** on your PC. That is Windows' built-in locked store for sign-ins.
- No password. Nothing in project files, logs or on DeloresAI's servers.
- **Disconnect** deletes them from your PC. To cancel the permission itself, remove Reelwright in LinkedIn's settings (see `manual.md`).

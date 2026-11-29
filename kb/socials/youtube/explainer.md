# YouTube: why it works this way

Checked against Google's docs on 2026-11-29.

## What does "Connect" do?

Connect uses **OAuth**, a way for one app to get limited permission from another without your password.

- You sign in on Google's own page in your browser. Reelwright never sees your password.
- Google asks whether Reelwright may upload videos for you. You click **Allow**.
- Google gives Reelwright two keys: a short one that lasts about **1 hour**, and a long-lasting one Reelwright uses to get new short ones.
- The long-lasting key keeps working until you remove access, or until it goes unused for 6 months. Then you click Connect again.
- YouTube is the one platform that needs no DeloresAI server in the middle. Google designed its desktop sign-in for apps like Reelwright.

## Why do I need a channel?

On YouTube, videos belong to a **channel**, not to your Google account. A Google account without a channel can't upload. Making one is free and takes a minute.

## Why might uploads be limited?

- **Long videos:** anything over 15 minutes needs a one-time phone check. It helps YouTube stop spam.
- **Shared daily allowance:** Google gives each app a daily number of uploads. Reelwright's is 100 a day, shared by everyone who uses Reelwright, and it resets at midnight Pacific time. DeloresAI can ask Google for more after a review.
- **Your channel's own limit:** YouTube also limits each channel's uploads per day, without saying the number.
- **"Unverified app" warning:** until Google finishes checking DeloresAI's app, Google shows a warning when you sign in, and only 100 people in total can connect.
- **Private?** Since November 2026, Google no longer forces uploads from unreviewed apps to private. Your video gets the visibility you choose.

## Shorts or normal video?

YouTube decides for you. A square or vertical video of 3 minutes or less becomes a Short. Use the wide 16:9 export to get a normal video.

## What does Reelwright store, and where?

- Your YouTube sign-in key and channel name, in **Windows Credential Manager** on your PC. That is Windows' built-in locked store for sign-ins.
- No password. Nothing in project files, logs or on DeloresAI's servers.
- **Disconnect** deletes it from your PC. To cancel the permission itself, remove Reelwright in your Google Account (see `manual.md`).

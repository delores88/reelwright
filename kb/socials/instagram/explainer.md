# Instagram: why it works this way

Short answers to "why is it like this?", checked against Meta's docs on 2026-11-29.

## What does "Connect" do?

Connect uses a standard called **OAuth**, a way for one app to get limited permission from another without your password.

- You sign in on Instagram's own page, not in Reelwright. Reelwright never sees your password.
- Instagram asks whether to let Reelwright see your basic profile and post for you. You click **Allow**.
- Instagram then gives Reelwright a **token**. A token is like a hotel key card: it opens only certain doors and stops working after a while.
- Instagram tokens last **60 days**. Reelwright renews yours before then while you keep using it. If it lapses, click Connect again.
- You can take the permission back at any time in Instagram's settings (see `manual.md`).

## Why do I need a Creator or Business account?

Instagram lets outside apps post only to **professional** accounts, meaning Creator or Business. Personal accounts can't be used through the API. Switching is free and you can switch back. One catch: a private account becomes public when you switch.

## Why might it not work for me yet?

Meta reviews every app that wants to post for people.

- DeloresAI, the maker of Reelwright, must pass **App Review** and **Business Verification**: Meta checks that the company is real and that the app does what it says.
- Until then, only a few test accounts that DeloresAI adds by hand can connect.
- Reviews often take weeks. In the meantime you can always post by hand (`manual.md`).

## Are there posting limits?

Yes. Instagram limits how many posts any app can publish for one account in a rolling 24 hours. Meta's own pages say 50 in one place and 100 in another, so Reelwright asks Instagram for your current number before each post. Reels posted through apps can be 3 seconds to 15 minutes long and up to 300 MB. By hand, reels can be up to 20 minutes.

## What does Reelwright store, and where?

- Only your Instagram **token** and account name, in **Windows Credential Manager** on your PC. That is Windows' built-in locked store for sign-ins.
- No password. Nothing in your project files, logs or on DeloresAI's servers.
- DeloresAI's sign-in helper passes the token straight to your PC and keeps no copy. It is needed because Instagram requires a company secret to issue tokens, and that secret can't safely ship inside a desktop app.
- **Disconnect** deletes the token from your PC.

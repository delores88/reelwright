<!--
The 0.5.9 Marketplace manifest links this notice in the public v0.5.9 source tag. Verify the link after tagging and before publishing.
-->

# Reelwright privacy notice

**Applies to:** Reelwright for Windows, 0.5.9, from DeloresAI.
**Last updated:** November 2026.

Reelwright is a free Windows app that turns a written brief into a narrated film. It is built to work on your own computer. This notice says what stays on your PC, what leaves it, where it goes and how to delete it.

**In short:** Reelwright has no DeloresAI account of its own and no servers that receive your films. It sends no analytics, crash reports or usage data. When you use a film or Socials setup chat, your signed-in Claude Code or Codex program sends the messages, attachments and tool results it uses to its provider. When you choose to publish directly, the service you select also receives the video and post text you approve. Publishing and reports happen only when you click for them.

## 1. What runs on your computer

These parts run on your PC and send nothing anywhere:

- **Narration** (the built-in voice), **pictures** (2D motion graphics) and **encoding** of the finished video (ffmpeg).
- **Captions**, if you turn them on: the timing of each word comes from Windows' own speech recognizer on your PC (the English speech model Windows already has). Subtitle files are saved in the film's folder.
- **The mixer**: the levels of narration, music, sound effects, ambience and recordings, ducking under the narration, the loudness target and the listen-before-approve preview are all worked out on your PC.
- **Your own files in a film**: photos, video clips, audio, music, logos and fonts you drop in are copied into the film's `assets` folder. Reelwright works out their length and size, makes small preview pictures, and writes a timed transcript of any speech with Windows' own speech recognizer, all on your PC.
- **Pictures, looks and brands**: composing scenes, animation, effects and color, and drawing logos and type are done on your PC. Saved looks and brands are kept in your Library folder.
- **The Library**: your films are ordinary folders, by default in `Videos\Reelwright`, or in a folder you choose in Settings.
- **The Recorder**: it uses the microphone only while its timer runs, and stops at Stop, Cancel or the time limit. Windows asks for microphone permission the first time. Clips are saved as WAV files in the film's `recordings` folder.
- **Reviews, notes, edits and undo history**: kept in the film's folder.
- **Your settings**: kept in Reelwright's folders on your PC (see section 9).

## 2. What goes to your own Claude or Codex

Reelwright does not include an AI model. It works through the **Claude Code** program (Anthropic), which is the default, or the **Codex** app (OpenAI), signed in with *your* account and plan. Reelwright never sees your password or sign-in tokens: each program keeps its own sign-in. API keys are not used, and Reelwright removes API-key settings from what it passes to these programs.

The program you chose receives, from that program, under your account:

- **Writing a script:** the film's brief, the previous script when there is one, your answers to its questions, and any files you attach in the composer (at most 32 files, 256 MB in all). It can read only the files you attached.
- **The Director** (the chat beside each film): your message, the files you attach to it, and the parts of the film it reads or changes with its tools (the script's lines and scene settings, and the film's edit history), so it can answer and edit.
- **Pronunciation help**, only when you ask: the word you selected, in the session that wrote that film.
- **Your own files, when the writer or the Director works with them**: the list of files in the film's `assets` folder (names, kinds, lengths and sizes), the timed transcripts of their speech, and the small preview pictures of your photos and videos (the writer looks at these to plan scenes). These go only to the program you chose, under your account, and only while it writes or edits that film.
- **Looks, brands and preferences**: the film's look and brand (colors, type, logo drawing) and your standing preferences from the tool tray (for example "always vertical"), as text at the start of each request.
- **Post text**, only when you ask for it on the Publish card: the film's title, script and chapters, its music credits and the destinations you selected, so it can draft a title, description, hashtags and tags for each one. You read and edit the drafts before anything is published.
- **Getting a track from Pixabay**, only when you start it and confirm: your search words, or the Pixabay track page you paste. Your program then works in a browser tab you can see: Claude Code through its Claude in Chrome extension, or Codex through its browser feature. It searches pixabay.com, offers up to five tracks, and opens only the one you pick. While it works, the page content and screenshots of that tab go to Anthropic or OpenAI under your account, as their browser tools do. Reelwright sends it no film content, passwords or cookies, and tells it not to use credentials. If the site asks you to sign in or solve a check, you do that yourself. You choose the downloaded file and confirm its credit before it is added to the film. Cancelling adds nothing.
- **A second opinion**, only if you turn it on (it is off by default and offered only when both Claude and Codex are signed in): the brief and the script go to the *other* program for a review.
- **Checking which models you have**, and the Claude Code check in Settings, send no film content. The Claude Code check runs the program's `--version` and asks it whether it is signed in.

**Socials setup chats.** When you start a setup chat, Anthropic or OpenAI receives your messages, the files you attach, the platform guide and the results your AI requests. Those results can include checklist progress, a connected account’s display name, type, connection status and sign-in expiry, and the names and dates of stored items. Browser tools can send visible page contents and screenshots to the same AI provider. Enter passwords, keys and codes in the service’s sign-in page or Reelwright’s masked prompt. Text pasted directly into chat becomes part of your message.

**Setup approvals.** Setup chats run in Auto or Manual. Claude asks before shell commands. Codex can run trusted read-only commands without asking and requests approval for other shell commands. Reelwright asks you to confirm before a setup chat opens a service’s sign-in page or replaces a stored item.

What Anthropic or OpenAI do with this data is set by their own terms and privacy policies, under your account. Reelwright adds no charge; your plan's usage limits apply.

## 3. The update check

When Reelwright starts and once a day while it stays open, it makes **one anonymous request** to deloresai.com's public Marketplace catalog to see whether a newer approved Reelwright exists. The request carries only the product name and version (`Reelwright/<version>`); no account, file, device or usage information. You can turn this off in Settings > Updates.

If you choose to update, you approve that exact release in your web browser on deloresai.com, signed in to your DeloresAI account; the Marketplace records that approval, as it does for any download. Reelwright then downloads the installer from the Marketplace, checks its signatures, size and SHA-256, and installs it only when you click Install.

## 4. First-launch downloads and music search

On first launch, Reelwright downloads the narrator's voice model (from Hugging Face) and ffmpeg (from GitHub), about 3.1 GB, and checks each file against a fixed SHA-256. These are ordinary file downloads: no project data is sent.

**Music search**, only when you or the Director search for music: the search words go to Openverse (api.openverse.org), which finds openly licensed recordings on Wikimedia Commons. Previews play from Wikimedia's file server (upload.wikimedia.org). When you add a track, Reelwright checks its license on its Commons page (commons.wikimedia.org) and downloads it from upload.wikimedia.org. No film content, account or usage information is sent. The track's title, artist, page and license are saved in the film's folder and added to the film's credits and post text. Music, sound effects, ambience and Recorder clips you add yourself are copied from your PC and send nothing. Getting a track from Pixabay through your Claude or Codex is described in section 2.

## 5. Accounts and publishing (optional)

**Manual export.** Reelwright saves the video and post text in the film’s `publishing\manual` folder. Your browser opens the site when you select its upload link. The service receives your file, text and audience choice when you submit them. TikTok, Facebook Pages, X and Vimeo use this route. It is also available for YouTube, LinkedIn and Instagram.

**Connected accounts.** View > Socials (Ctrl+4) shows which accounts can post. Connect opens the service’s consent page. The service sends its sign-in response to Reelwright on this PC. Reelwright keeps access tokens and any refresh tokens in Windows Credential Manager under your Windows account. Direct publishing sends the reviewed video, text and options when you click **Publish**. The setup chat cannot press that button.

When Reelwright reads your connected accounts, it can use the saved Google grant to renew an expiring YouTube sign-in and verify the channel. A renewal sends credentials to Google. Your film and post text stay on the PC during that check.

- **LinkedIn.** On a clean install, you upload the exported H.264 video and caption on LinkedIn. Direct personal-feed posting requires the registration owner’s matching app secret in Windows Credential Manager and a connected member account. LinkedIn receives a sign-in request for `openid`, `profile` and `w_member_social`. Reelwright reads the member identity and display name. When you publish directly, LinkedIn receives the reviewed video, title, post text and audience. Company Page posting is unavailable.
- **YouTube.** A public install offers guided export. A configured Google desktop registration enables direct upload. Google receives a request for `youtube.readonly` to identify your channel and `youtube.upload` to upload the video you approve. YouTube receives the reviewed video, title, description and publishing choices. If your setup chat asks for platform status, the chosen AI provider can receive the channel display name and connection status as described in section 2. Reelwright uses Google user data for account setup, channel identification and uploads that you request. DeloresAI does not sell that data or use it for advertising or AI training. Reelwright’s use and transfer of data received from Google APIs follows the [Google API Services User Data Policy](https://developers.google.com/terms/api-services-user-data-policy), including its Limited Use requirements.
- **Instagram.** A public install offers manual posting. Direct Reel publishing requires an eligible Creator or Business account and a locally configured Meta app registration. Instagram receives the sign-in request for `instagram_business_basic` and `instagram_business_content_publish` and provides the account identity. For a direct post, Meta receives the caption and video for the connected account. The alternate URL route needs a public HTTPS video host. This release includes no host and stops before sending a URL. Direct byte upload through Instagram Login remains unconfirmed. Personal accounts post manually.

**What Socials keeps.** App registration secrets, setup keys or passwords you choose to save, and connected-account tokens are stored in Windows Credential Manager. Socials lists setup items by name and date. Reelwright’s secret tools return only item names to Claude or Codex and redact stored values and current account tokens from setup records, events and tool replies, including after restart. No setup tool releases a stored secret to either AI. When capturing a matching clipboard value, Reelwright clears it and attempts to remove its entry from Windows clipboard history. If removal fails, it tells you to clear the entry with Windows+V. A rejected format leaves the clipboard untouched.

**Removal.** Choose **Disconnect** in Socials to remove an account and its tokens from this PC. Use **Delete** on stored setup items to remove local app registrations, keys or passwords. Disconnecting leaves posts on the service and local receipts in the film’s `publishing\receipts` folder. Revoke the app separately in Google Account permissions, LinkedIn’s permitted services, or Instagram’s Apps and websites settings. Section 9 lists the local records and how to erase them. [Google Account permissions](https://myaccount.google.com/permissions) · [LinkedIn permitted services](https://www.linkedin.com/help/linkedin/answer/a519947)

## 6. Render helpers (optional)

If you add another Windows PC of yours as a render helper, Reelwright connects to it over SSH with a key you point to (the key stays where it is), and copies a small helper program and job files to it. Nothing is sent until you press a helper action. The helper keeps those files in Reelwright's folder on that PC until you remove them. When a film uses your own files, the photos, video clips, fonts and logos that the scenes sent to the helper need are copied to it as well.

## 7. Reports (opt-in)

**Help > Send a report** is the only way Reelwright helps you send diagnostics, and it never sends anything by itself.

- Reelwright puts together a small report on your PC and **shows you every line of it** before anything else happens.
- It contains: the Reelwright and Windows versions; whether Claude Code and Codex are found, their versions, and whether they are signed in; whether the film engine is ready; this session's film jobs (steps, states, counts, timings and error titles); and the status bar's recent messages.
- It never contains your films, briefs, scripts, narration or attached files; sign-ins, tokens, passwords or cookies; or account names or email addresses. Before it is shown, Reelwright also replaces anything that looks like a key or token, web addresses' paths, email addresses, folders under your Windows user folder (shown as `%USERPROFILE%`), your Windows user and computer names, and the names of your films and projects.
- **Save** writes exactly that file where you choose and opens Reelwright's private report page on deloresai.com. **You** decide whether to upload it there, signed in to your DeloresAI account. Only you and Reelwright's publisher can read it; the Marketplace keeps it for 90 days, and you can delete it sooner on that page.

## 8. No telemetry

Reelwright sends no analytics, no crash reports and no usage data to DeloresAI or anyone else. There are no advertising or tracking components. Apart from what sections 2 to 7 describe, Reelwright's own code makes no network connections. (Windows, and the Microsoft Edge WebView2 runtime that draws Reelwright's window, behave under Microsoft's own terms.)

## 9. Where your data is, and how to delete it

| What | Where | How to delete it |
|---|---|---|
| Films, scripts, narration, renders, recordings, music tracks and their credits, captions, notes, Director conversations, post-text drafts, publishing receipts | Each film's own folder in your Library (default `Videos\Reelwright`) | Delete the film in the Library (it goes to the Recycle Bin), or delete its folder |
| Your own files in a film, their preview pictures and transcripts, the film's look and brand | The film's `assets`, `asset-cache` and `design` folders | Remove a file in the asset bin (or ask the Director), or delete the folder |
| Saved looks and brands | Your Library folder's design store | Delete them in chat, or delete the folder |
| Tool tray preferences | `%APPDATA%\com.deloresai.reelwright\tray.json` | Say "Forget my preferences" in chat, or delete the file |
| Files dropped or pasted into the composer | `%LOCALAPPDATA%\DeloresStudio\Reelwright\inbox` (copies; cleared after a week) | Delete the folder |
| Downloaded voice model and ffmpeg | `%LOCALAPPDATA%\Reelwright\components` | Delete the folder (Reelwright offers to download them again) |
| Settings, window layout, the Library location, update records | `%APPDATA%\com.deloresai.reelwright` and `%LOCALAPPDATA%\com.deloresai.reelwright` | Delete the folders after uninstalling |
| Connected YouTube, LinkedIn or Instagram accounts and their tokens | Windows Credential Manager and account records in `%LOCALAPPDATA%\Reelwright\Publishing` | Disconnect in Socials and revoke the grant at the service. To erase remaining local publishing history, close Reelwright and delete the Publishing folder |
| App registration secrets, saved setup keys or passwords | Windows Credential Manager | Choose Delete for the stored item in Socials. An owner-provisioned registration can also be removed from Windows Credential Manager |
| Setup chats, attachments, work files, checklist and stored item names and dates | `%LOCALAPPDATA%\Reelwright\Setup` | Archive hides the chat. To erase all local setup history, first delete unwanted stored credentials in Socials, then close Reelwright and delete the Setup folder |
| Render helper records | `%LOCALAPPDATA%\Reelwright\bridge` on this PC; Reelwright's folder on the helper | Forget the helper and remove its worker in Reelwright |
| What Claude or Codex received | With Anthropic or OpenAI, under your account | Under their own privacy settings and policies |
| A report you uploaded | The DeloresAI Marketplace | Delete it on Reelwright's report page (it expires after 90 days) |

Uninstalling Reelwright removes the app. It leaves your films and downloaded components in place, so you can keep or delete them yourself.

## 10. Changes and contact

If a later version changes what leaves your computer, this notice and that version's release notes will say so.

Questions or requests: use Help > Send a report, or the Reelwright page on the DeloresAI Marketplace, [deloresai.com/apps/reelwright](https://deloresai.com/apps/reelwright).

<!--
Sources checked for each section (claude/rw-011):
1 Local: crates/rw-studio/src/location.rs (Videos\Reelwright), crates/rw-studio/src/recorder.rs and crates/rw-record (<film>\recordings, timer), docs/LISTING.md 4.3.
2 Providers: crates/rw-agents/src/session.rs (API-key variables removed from the child's environment; Claude account sign-in required, Codex forced_login_method="chatgpt"); crates/rw-agents/src/attachments.rs and spikes/s3-agents/RESULT.md (32 files, 256 MiB, read only what was attached); the Director's tools (film_state, film_history, set_sentence_text, set_scene_params, add_scene, move_scene, remove_scene, take_pick, undo, redo, read_attachment, ask_user); crates/rw-agents/src/film/pronunciation.rs (the selected word, resumed writer session); crates/rw-agents/src/opinion.rs (brief and script to the other provider; app off by default, offered only when both are signed in); app/src-tauri/src/onboarding.rs (--version only) and crates/rw-studio/src/providers.rs (rw-agents models).
3 Updates: app/src-tauri/src/updates.rs (CATALOG GET, user_agent "Reelwright/<version> (+https://deloresai.com)", no cookie or account; once a day; Settings > Updates switch) and docs/UPDATER.md.
4 Downloads: components/vendor.windows-x64.json, docs/LISTING.md 4.7.
5 Publishing and Socials: docs/SOCIAL-SETUP.md section 7, app/src-tauri/src/socials.rs, crates/rw-studio/src/setup_tools.rs, crates/rw-publish/src/instagram.rs, and crates/rw-publish (oauth.rs scopes youtube.upload, youtube.readonly; openid, profile, w_member_social; vault.rs Windows Credential Manager; lib.rs %LOCALAPPDATA%\Reelwright\Publishing\intents.sqlite; project.rs publishing\receipts), docs/PUBLISHING.md (no browser automation), docs/LISTING.md 4.2 (disconnect does not call the provider's revoke endpoint).
6 Helpers: crates/rw-bridge (lib.rs %LOCALAPPDATA%\Reelwright\bridge), docs/LISTING.md 4.2.
7 Reports: app/src-tauri/src/report.rs and app/src/shell/report.tsx; DeloresAI docs/publishing/private-workflow-reports.md (visibility, 90-day retention, deletion).
8 Telemetry: docs/LISTING.md 4.9 (HTTP clients only in rw-components, rw-publish and the app's updater); report.rs sends nothing.
9 Folders: crates/rw-studio/src/attach.rs (inbox, tidy after a week), crates/rw-studio/src/engine_setup.rs (components), app/src-tauri/tauri.conf.json (identifier com.deloresai.reelwright) and app/src-tauri/src/update_storage.rs.
-->

# Reelwright Marketplace listing and disclosures (0.5.9, early access)

The 0.5.9 listing and privacy disclosures below describe the public installer and identify the registrations needed for direct publishing. The release generator takes its Marketplace copy from `tools/release/manifest.template.json`. Sections 5 through 8 include earlier review evidence.

For the publishing prerequisites, see sections 4.1 and 4.2. Packaging and provider sign-in are separate checks.

Sources: the Marketplace checklist (`docs/inbox/4db3a2a1-8710-48f1-87c7-a8bcc8b7486c.md`), the Marketplace values answer (`docs/inbox/codex-marketplace-reelwright-values-20261125-01.md`), `docs/MARKETPLACE.md`, `docs/PUBLISHING.md`, `docs/ARCHITECTURE.md`, `docs/HARDWARE.md`, the `RESULT.md` files under `spikes/`, and the code.

## 1. Listing summary (one line, 196 of 240 characters)

> A free editing and post-production studio for Windows, from a first video to pro footage. Direct it by chat with your own Claude Code or Codex, or finish it by hand: cut, color, sound, titles, 3D.

## 2. Description (manifest `description`, word for word)

Reelwright is a free editing and post-production studio for Windows, for everyone from a first-time creator to a working editor. Describe the film in a chat and your own Claude Code or Codex builds it on your PC: the script, the edit, color, sound, motion graphics and 3D, captions, and every shape each platform wants. Then keep directing it by chat, or finish it by hand with real tools. This is early access: expect rough edges.

Finish it by hand. Edit on a multi-track timeline under the player: move, trim, split, ripple, roll and slip clips, add dissolves and markers, preview the edit in the player and render it. Cut a talking clip by its words: select them in its transcript and delete them, or tick the filler words and long pauses Reelwright finds. Hand the edit to DaVinci Resolve, Final Cut Pro or Premiere Pro as OTIO, FCPXML, XML or a CMX 3600 EDL, and import those back. Trim with In and Out. Grade with exposure, contrast, saturation and warmth, color wheels for shadows, midtones and highlights, curves, temperature and tint, sharpen, noise reduction and your own .cube LUTs. The wheels, curves and color sliders preview live, and scopes (a waveform, an RGB parade, a vectorscope and a histogram) show the frame with its grade as it will be saved. Mix with volume, fades and a loudness target (-14 LUFS for YouTube, -16 for LinkedIn), with a waveform and a level meter. Clean up a voice in one click with Voice, or by hand with noise reduction, a low cut, a three-band EQ, a compressor and a de-esser, and export dialogue, music and effects stems. Steady a shaky shot, change a clip's speed with the pitch kept, and blur faces, screens or number plates with boxes you place. Choose Use the graphics card to save H.264 and HEVC on an NVIDIA card. Add titles, lower thirds, text and logos or watermarks that fade or slide in. Animated shots built in Blender stay live scenes: the animation and effects editor shows Blender's own picture, with layers you drag, scale and rotate, motion paths, keyframes with easing and a timeline. Every change is saved as a new version; the original is never touched. The title bar switches between Edit, Library, Machines and Socials, and Back to the film's name returns to it in one click.

The chat and your own hands work on one edit. The film's chat sets each clip's grade, sound, fixes and speed as settings you can change, from a reference of every setting written into the film. A value you set yourself gets a pin and stays yours: if the chat changes it without being asked, Reelwright puts it back and tells you. The chat never replaces your footage: a file it has to process goes next to the original, and Use the original puts the original back.

Bring the footage you have. Phone clips, screen recordings and camera files, including Sony S-Log3 (recognised from the XML file the camera writes beside each clip, and converted to normal Rec.709 color), ProRes, DNxHR, CineForm, 10-bit and 4:2:2 H.264 or HEVC, and MXF. Footage the player can't open plays through a preview copy made on your PC, while edits and renders always use the original. Save delivery files as H.264 or HEVC 10-bit, or masters as ProRes 422 HQ, ProRes 4444 or DNxHR HQX with uncompressed sound. Camera RAW (BRAW, R3D, ARRIRAW) isn't supported yet: export ProRes or DNxHR from your camera's software first.

Direct it by chat. You describe the film. Claude, through the Claude Code program and your own Claude subscription, writes the script and scene plan; Codex, through your ChatGPT plan, can write it instead. You read and approve the script before anything is voiced, and you choose which other steps (storyboard, voice, music, cut) stop for your review. Reelwright then narrates it with one built-in British English voice, renders 2D motion-graphics scenes and encodes a 60 fps MP4 with ffmpeg, all on your own computer, in the shape you pick: landscape 16:9 (1920x1080), vertical 9:16 for Shorts, TikTok and Reels (1080x1920), square 1:1 (1080x1080) or portrait 4:5 (1080x1350). Captions are optional: subtitle files (SRT and VTT), burned into the video, or both, timed to the narration by Windows' own English speech recognizer on your PC. Music: Claude or you can search openly licensed recordings on Wikimedia Commons through Openverse, or have your own Claude or Codex search Pixabay in a browser tab you can see and fetch the one track you pick. You can also import your own or licensed music, sound effects, ambience and Recorder clips. Each track's artist, license and page are recorded and credited in the post text. The mixer covers every sound: narration, music, effects, ambience and recordings, each with level, mute, solo and pan. Auto lowers everything under the narration and sets the loudness to -14 LUFS; Manual lets you set each track's start, trim and level changes by hand. You can listen to the mix before approving the music step, and remove tracks you no longer want. On the Publish card, Claude can draft post text for each destination you selected (title, description, hashtags, tags and chapters, each switchable, checked against that platform's length limit), which you edit before anything is posted. A Library keeps your films. If you change one line, only the affected narration and scenes are redone. A Recorder captures short microphone clips inside the app, for example how a name should sound; the microphone is on only while you record.

Your own files and free composition. Drop photos, video clips, audio, music, logos and fonts into a film (or drag them onto the app). Reelwright indexes them on your PC: length, size, a preview picture and a timed transcript of any speech. Claude then plans each scene freely around them: full-frame or picture-in-picture video and photos with slow pans and zooms, split screens, titles with words animated in one at a time, charts, logos and transitions, a clip's own sound, in 16:9, 9:16, 1:1 or 4:5. Looks, animation and a whole brand (palette, type from a bundled set of open-licensed fonts or your own, a vector logo, an intro and outro) are made by asking in chat, and saved looks and brands carry across films. A tool tray beside the chat offers quick-start prompts, short guided questions and standing preferences such as always vertical; everything it does is a message you could type yourself.

What you need. A Windows 11 PC with 8 GB of memory and about 8 GB of free disk, and the Claude Code program signed in with your Claude account (or, instead, the Codex app signed in with ChatGPT). On first start Reelwright checks that Claude Code is installed and signed in, shows its version, and links to Anthropic's install page if it is missing. If it isn't signed in, Sign in to Claude runs Claude Code's own sign-in, which opens Claude's page in your browser to approve it: no terminal, and Reelwright never sees your password. Codex signs in the same way. Without Claude Code or Codex the script step cannot run. Getting music from Pixabay with Claude also needs Anthropic's Claude in Chrome browser extension; with Codex, its browser feature. Reelwright adds no charge, and your provider's usage limits apply. API keys are not used.

Setup. The installer carries the app and its film engine. On first launch Reelwright downloads the narrator voice model and ffmpeg: 3,118,262,289 bytes (about 3.1 GB). Blender isn't bundled: install it yourself for editable 3D shots on this PC (see Early features for render helpers). The downloads come from the hosts listed under permissions, are checked against fixed SHA-256 hashes in a catalog that ships inside the installer, and are not scanned by the Marketplace. Narration runs on the processor, about 2.7 seconds per second of speech on a 16-core laptop and slower on weaker PCs. GPU narration is not working yet.

Early features. Render helpers: you can add other Windows PCs with NVIDIA RTX cards on your network, reached over SSH, and run test renders on them. Install Blender on a helper (Machines) uses a Blender 4 or newer already there, or downloads Blender 4.5.10's official Windows installer from Blender's mirrors on that PC, checks it against a pinned SHA-256 and Blender Foundation's signature, and installs it for that user without administrator rights. Sending a film's own scenes to a helper is not part of this release. Socials (Ctrl+4) includes a checklist, a manual and a setup chat with your own Claude or Codex for YouTube, LinkedIn, Instagram and TikTok. Publish shows the connected account and links to the manual. LinkedIn personal-feed posting requires the registration owner’s matching app secret on this PC and a connected member account. Other PCs prepare a compatible MP4 and caption for LinkedIn. Public installs offer guided export for YouTube and Instagram. A separately configured Google desktop registration enables YouTube upload. Instagram Reel publishing requires an eligible Creator or Business account and a local Meta app registration. The Instagram direct upload has not been confirmed live. For TikTok, Facebook Pages, X and Vimeo, you upload the prepared video and text on the site yourself.

Updates. Reelwright checks deloresai.com for a newer approved release when it starts and once a day; you can turn this off in Settings. The check sends no account, file or usage information. You approve each update in your browser, Reelwright verifies the download, and it installs through ordinary Windows setup when you choose Install. Your films, components, settings and accounts stay where they are.

Reports. Help > Send a report gathers a small diagnostics file (the app and Windows versions, whether Claude Code and Codex are found and signed in, and the state of recent film jobs) and shows you every line of it first. It never contains your films, briefs, sign-ins or account names. Reelwright does not upload it: you attach it yourself on Reelwright's private report page on deloresai.com.

Editable Blender scenes need a separately installed copy of Blender. Translated captions are not included. Tags and subtitle files are not uploaded with a post; Reelwright tells you to add them on the platform's own page.

## 3. How a reviewer can try the AI feature

**The AI feature.** A Claude session (or, instead, a Codex session) writes a film script and scene plan from a written brief, asks the user questions when the brief is thin or conflicts, and hands the result to local narration and rendering. The AI part is the writer session. Narration (Ming-3.0-tts-0.5B), motion rendering and encoding are local programs.

**What the reviewer needs**
- A Windows 11 PC with 8 GB of memory and about 8 GB of free disk, and an internet connection for first-launch setup (3,118,262,289 bytes, about 3.1 GB: the narrator model and ffmpeg).
- **One of:** the Claude Code program (`claude.exe`) signed in with a Claude account, or the Codex app or program signed in with ChatGPT. It is their own subscription. Reelwright supplies no keys, credits or test account.
- API keys are ignored on purpose. The app strips `ANTHROPIC_API_KEY`, `OPENAI_API_KEY` and similar variables from the provider's environment (`crates/rw-agents/src/session.rs` lines 29 to 36) and refuses a Claude program that is not signed in with a Claude account (line 395).
- Nothing to buy from DeloresAI. The free-app rules are met: no trial, no paid unlock, no publisher-sold credits.

**Steps.** These come from the interface source and the slice 2 and 3 acceptance runs. I did not run them through the interface, because I was told never to launch the app.
1. Install Reelwright and start it. The Get the film engine screen lists the narrator model and ffmpeg with their sizes and sources; choose Download and wait until it finishes (Cancel keeps what arrived, Resume carries on).
2. In **Library**, choose **New film**.
3. In the composer, pick **Claude** or **Codex** and a model (the lists come from your signed-in program), then write a brief of two or three sentences. Example: "A 30-second film explaining why empty shelves point to a replenishment problem, for store managers. Three scenes."
4. The writer session runs. It may stop with a question card, for example when two figures disagree. Answer it. A measured script stage with a question used about 13,800 tokens on Claude and about 51,000 on Codex.
5. The script review opens. Read it, edit a line if you like, and choose **Approve script**. **Nothing is narrated or rendered before this click.**
6. Reelwright narrates, renders the 2D scenes and encodes the film. With the default review settings it stops once more at the cut: open Cut review from the card in the chat and choose **Approve cut** (Film > Review settings chooses which of the script, storyboard, voice, music and cut stop). In the integrated check, a 2.3-second one-scene film took 18 to 22 seconds from approval to a verified MP4 on a 16-core laptop. Narration costs about 2.7 seconds per second of speech there, so a one-minute film takes a few minutes of narration plus rendering. Play the result in Studio.
7. Edit one narration line and make again. Only that line's narration and its scene are redone (slice 2 acceptance).

**Without a sign-in.** The app shows a sign-in-needed card for that provider, sends nothing, and the script step does not run. The local parts still open: the Library, notes, script review of an existing script, the Machines screen. **A reviewer without a Claude or Codex subscription cannot exercise the AI feature**, and no sample project ships in 0.0.1-beta.1. The engine makes a film from a project folder that already holds an approved `script.json` without calling any provider (the integrated test did this with zero provider turns), but no menu path is built for that and I did not test it from the interface. Tell the Marketplace reviewers this plainly instead of promising a demo mode.

**Proof on file.** `spikes/s3-agents/RESULT.md` (both providers completed a live script stage with a question), `spikes/ui-slice2/RESULT.md` (brief to film through the app's own calls), `spikes/s9-integrated-sidecars/RESULT.md` (five-program film, 139 frames, decoded to the end).

## 4. Disclosures

One section per item of the Marketplace checklist. Quoted manifest text is marked with the field name.

### 4.1 Accounts, subscriptions and fees

| Service | Required? | Fee | Notes |
|---|---|---|---|
| Claude (Anthropic), through the Claude Code program | One of Claude or Codex is required for the script step | The user's own Claude subscription and its limits. Reelwright adds nothing | Claude account sign-in only |
| Codex (OpenAI), through the Codex app or program | The other half of that "one of" | The user's own ChatGPT plan and its Codex limits | ChatGPT sign-in only (`forced_login_method="chatgpt"`, `session.rs` line 802) |
| YouTube (Google) | Optional | Google quota and YouTube terms apply | Guided export on a public install. Direct upload requires a configured Google desktop registration and a connected channel |
| LinkedIn | Optional | LinkedIn terms apply | Member-feed posting on the registration owner’s configured PC. A clean install offers guided export |
| Instagram (Meta) | Optional | Meta terms and limits apply | Guided export on a public install. The conditional Reel route requires a local app registration and eligible Creator or Business account |
| TikTok, Facebook Pages, X, Vimeo | Optional manual posting | Platform terms apply | Prepare the video and text locally, then upload on the site |
| Hugging Face, GitHub | Not accounts. Anonymous downloads | None | Component hosts, section 5 (Blender is not included) |
| Render helpers | Optional | None | Other Windows PCs you own, with OpenSSH Server and an NVIDIA RTX card |

DeloresAI charges no model, compute or API fee. Local compute is the user's own PC. Reelwright creates no third-party account for the user.

### 4.2 Local editing, optional SSH/GPU helpers, and social publishing

| | Local film making | Optional render helpers (early) | Optional publishing (early) |
|---|---|---|---|
| What it does | Script, narration, render, encode and edit | Add a Windows PC and run a render over SSH | Prepare files for manual posting or publish to an eligible connected account from a review card |
| Who receives what | The chosen AI provider receives the brief, messages, attachments and tool results used in your chat | The helper receives its worker and job files over SSH | The connected service receives the video, text and post settings you approve. Instagram byte upload is unconfirmed live and the alternate URL route lacks a video host in this release |
| When transfers begin | When you use the provider, including a Socials setup chat | When you start a helper action | Account details arrive during sign-in. Submit the video with Publish on the review card or by uploading it on the site |
| Retained where | Film files in your Library, setup chats in your local Setup folder, provider records under its policies | Job files on the helper and trust records on this PC | Local account tokens in Windows Credential Manager, publishing records on this PC, receipts in the film and posts on the chosen service |
| How you disconnect | Sign out in the provider’s program | Forget the helper and remove its worker and SSH authorization | Disconnect in Socials, then revoke access in the service’s settings. Use Delete in Socials to remove a saved setup item separately |
| Network | Internet for the script step and setup | Private addresses only (10/8, 172.16/12, 192.168/16, 169.254/16, 100.64/10). A public address is refused unless you explicitly allow that one helper (`crates/rw-bridge/src/net.rs`) | Internet, official HTTPS APIs only, redirects off, no proxy (`crates/rw-publish/src/transport.rs`) |

Social publishing uses these routes.

- **YouTube.** Guided export is available on a clean install. With a configured Google desktop registration, Connect reads the channel using `youtube.readonly`. Reelwright uses the saved grant to renew access with Google when needed and verifies the channel again. Review your visibility, audience and disclosure choices before clicking Publish to send the video using `youtube.upload`.
- **LinkedIn.** Guided export prepares an H.264 MP4, AAC audio and your caption for manual upload. Direct posting to a personal feed requires the registration owner’s local secret matching the public client ID and a member grant. Review the account and audience before publishing. Company Page posting is unavailable.
- **Instagram.** A clean install opens **Do it myself**. Direct Reels need a local app registration with publishing access and an eligible Creator or Business account. Personal accounts upload manually. Direct byte upload with Instagram Login is unconfirmed. The alternate URL route stops before sending because this release has no video host.
- **Other sites.** TikTok, Facebook Pages, X and Vimeo use manual export. The film and caption are saved in `publishing\manual`. You submit them in the site’s own composer.
- **Duplicates and failures.** A second click or an unresolved earlier dispatch stops a new upload. An ambiguous final LinkedIn post stops as "unknown" and needs a person to check the account.

### 4.3 File access

Manifest `permissions.filesystem`:
- Reads and writes the project folders you choose (default Videos\Reelwright) and the picture, audio and font files you import or attach.
- Stores downloaded components, settings, helper trust files and publishing records in Reelwright's own folders under %LOCALAPPDATA%.
- Stores setup chat history, attachments, work files, checklists and credential names and dates in %LOCALAPPDATA%\Reelwright\Setup.
- Writes each film's renders, narration and finished video inside that film's folder; exports publishing copies to publishing\manual there.
- Reads the SSH key file you point to for render helpers (not copied) and runs the system OpenSSH client.

Also true, and not a manifest field: the **microphone** is opened by the Recorder only while its timer runs (Record clip in the composer, the Recorder dock, or "Record how it should sound" in Voice review) and closed at Stop, Cancel or the time limit (`crates/rw-studio/src/recorder.rs`, `crates/rw-record`). Clips are 48 kHz mono WAV files in the film's `recordings` folder and leave the PC only if you attach one to a message. Windows asks for microphone permission the first time.

Also true, and not a manifest field (0.9.0): the **camera** and the **screen** are opened only by the Recorder dock's "Camera and screen" tab (or Tools > Record the camera or screen, or the film's chat through the film's `edit/recorder.json`): the camera and microphone while that tab shows their live preview or records, the screen only from Record, after you pick a screen or window in Windows' own picker, and all of them closed at Stop, Cancel, or when the tab or the film is closed (`app/src/studio/capture-state.ts`). Reelwright's own page gets the camera and microphone without a browser prompt (`app/src-tauri/src/window.rs`); Windows' privacy settings still decide, and when they block the camera or microphone the Recorder says where to allow it and never changes the setting. Takes are H.264 and AAC MP4 files in the film's `assets/recordings` folder, made on this PC with the app's FFmpeg, and leave the PC only if you attach, render or publish them.

Also true, and not in the manifest for lack of room. Reelwright looks for its engine programs in its install folder and, if present, in fixed developer folders on the author's machine (`crates/rw-studio/src/tools.rs`, rule 5). It holds the engine programs open read-only while a film uses them. Attached files are copied into the film's attachment store, and the writer session can read only the files you attached (at most 32 files, 256 MiB, 64 KiB per read). It does not browse your disk.

### 4.4 Credentials

Manifest `permissions.credentials`:
- Claude and Codex retain their own AI sign-ins. Reelwright's setup tools return only stored item names and keep secret values out of the chat.
- Socials uses Windows Credential Manager for publishing tokens, local app registrations and any keys or passwords you choose to save.
- Confirm before setup opens provider sign-in or replaces a stored item. Disconnect to remove local account tokens. Delete saved setup items separately.
- Render helpers use an SSH key you point to; the key stays where it is.

Reelwright never sees a Claude or ChatGPT password or token, because the provider's own program holds it. The Publish step never hands a token to a Claude or Codex session. A session can only ask for a review card.

### 4.5 Network destinations

Optional direct publishing contacts Google, LinkedIn or Meta. Instagram uses api.instagram.com and graph.instagram.com for its account and publishing APIs. A direct byte upload uses rupload.facebook.com. In a manual export your browser opens the destination. Component downloads, music search and Marketplace updates make their own requests. Claude or Codex contacts its provider under your sign-in. Optional render helpers use SSH.

### 4.6 Background activity and elevation

No administrator rights: the installer is per-user (`installMode: currentUser`, `tauri.conf.json` line 43). No Windows service, no scheduled task, no startup entry. Reelwright runs only while it is open; its update check (section 4.8) runs inside the app, when it starts and once a day while it stays open, and can be turned off in Settings > Updates. Child programs (writer, narrator, renderer, encoder) run only while a film is being made, in a Windows job so they stop with the app. On a render helper the worker runs only during a job, and jobs end with the SSH session (a known limit, `spikes/s7-bridge/RESULT.md`). Manifest: `elevation: false`, `backgroundServices: false`.

### 4.7 Downloaded models and executables

Fetched on first launch. The Marketplace does not scan them, and the listing says so.

| Component | Source (pinned) | Size | SHA-256 | License |
|---|---|---|---|---|
| Ming-3.0-tts-0.5B weights `model.safetensors` (manifest `models`) | `huggingface.co/inclusionAI/Ming-3.0-tts-0.5B`, revision `e5bd8da3...` | 2,959,055,504 B | `45c4d78d...d674c` | MIT. Safetensors, no pickle, no remote code |
| `campplus.onnx`, tokenizer and config files | same revision | 28,303,423 B and small files | `a6ac6a63...0d73` | **Not declared in the manifest. See section 7** |
| Blender 4.5.16 LTS | Not included: optional in the catalog, never requested by the app, and no longer in the manifest's `executableDownloads` | (0.6.0: see the next row for the helper installer) (398,426,797 B) | `e258e90a...0ce6` | GPL-3.0-or-later |
| Blender 4.5.10 Windows MSI (`executableDownloads`, 0.6.0) | Six official Blender mirrors (download.blender.org refuses scripted downloads), fetched **on a render helper** by Machines > Install Blender, never on this PC | 360,173,568 B | `38a3f6ee...c957`, plus Blender Foundation's Authenticode signature | GPL-3.0-or-later |
| ffmpeg 9.1 essentials with x264 (`executableDownloads`) | `github.com/GyanD/codexffmpeg` release 9.1 | 119,467,219 B | `b9bbbb3a...58fd` | GPL-3.0-or-later. Source offer needed |

First launch downloads every required part of the catalog (`components/vendor.windows-x64.json`, generation 3): the narrator's four files (2,998,795,070 B) and ffmpeg (119,467,219 B), **3,118,262,289 bytes** in all. The component manager (`crates/rw-components`) accepts only the catalog it was built with (its SHA-256 is compiled in, and the installer carries both; docs/RELEASE-KEYS.md), refuses older catalogs, checks every SHA-256 before unpacking, and switches in a complete set at once. Nothing is run from the download folder. The installer itself is not code-signed, so Windows SmartScreen may warn. **Not pinned and not downloaded in this release:** NVIDIA runtime libraries, a transcription model, a music library, 3D templates.

### 4.8 Updates and rollback

Reelwright has the DeloresAI native updater (`docs/UPDATER.md`), the same one CodaClauda and RTXBridge ship. When the app starts and once a day (Settings > Updates, on by default), it makes one anonymous request to deloresai.com's public catalog. If a newer accepted stable release exists, the app says so; nothing more happens without the user. The user approves the exact release in the browser (a code match and the terms), then chooses Download, then Install. The download is checked against two signed Marketplace envelopes, its size and its SHA-256. Install waits until no film job, Director message, publish upload, recording or render-helper action is running and nothing holds Reelwright's programs, then hands over to ordinary interactive Windows setup over the existing installation and reopens Reelwright. There is no silent install and no fallback to GitHub. Components change only through a new catalog, which arrives with a new app version, and switch in whole. This is the first release, so there is nothing to migrate or roll back to. Projects are plain folders that the installer never touches, and uninstalling leaves them and the downloaded components in place. Installing an older version over a newer one is not supported until a project-format version check exists. Manifest: `updater.mode: coordinated` (as CodaClauda 0.2.0 and RTXBridge publish it), `rollback.dataCompatible: true`, `backupRequired: false`.

### 4.9 Privacy and telemetry

The manifest links the versioned [0.5.9 privacy notice](https://github.com/delores88/reelwright/blob/v0.5.9/docs/PRIVACY-REELWRIGHT.md).

Manifest `privacy`:
- *dataLeavesDevice:* The Claude or Codex program you use sends your film brief, script, notes, answers and attached files to Anthropic or OpenAI under your account. A Socials setup chat can send its messages, attachments, platform checklist, connected account display name, type, status and expiry, stored item names and tool results to that provider. If you use its browser tools, page content and screenshots can also reach that provider. Reelwright’s setup tools never give either AI the value of a stored secret or sign-in token. Enter credentials in the service’s sign-in page or Reelwright’s masked prompt. Narration, rendering and encoding run locally. Component downloads send no project data. Music searches send your search terms to the source. An optional render helper receives job files over SSH. A connected service receives the browser sign-in request and returns account details. On a direct Publish click, Google receives the reviewed video, title, description and options, LinkedIn receives the video, title, commentary and audience for your member feed, or Instagram receives the video, caption and account for a Reel. The alternate public URL route has no video host in this release. Guided export writes local files. You submit the file and text to the service yourself. Public installs offer guided export for YouTube and Instagram, and for LinkedIn on a PC without the owner’s matching registration. TikTok, Facebook Pages, X and Vimeo are manual. Microphone clips stay in the film unless you attach them. The optional daily update check sends the app name and version. If you approve an update, the Marketplace records that approval under your account. Film content and setup secrets do not go to DeloresAI.
- *retention:* Your films, drafts and receipts stay in your Library until you delete them. Local publishing history is in Reelwright’s Publishing folder. Each platform keeps posts under its own terms. Disconnect in Socials to remove an account and its tokens from this PC, and revoke access at the provider separately. Local app registrations and any passwords or keys you choose to save use Windows Credential Manager. Delete stored setup items in Socials. The Setup folder under %LOCALAPPDATA%\Reelwright contains setup chats, work files, the checklist and stored item names and dates. Archiving hides a chat. To erase local setup history, first delete unwanted saved credentials in Socials, then close Reelwright and delete that folder. Anthropic or OpenAI retains the data its program received under your account settings and its policies. A render helper keeps job files until you remove them.
- *telemetry:* None. Reelwright sends no analytics, crash reports or usage data to DeloresAI or anyone else. Help > Send a report only saves a file you can read first; you choose whether to upload it on deloresai.com.

Checked in code: none of `reelwright.exe`, `rw-bridge`, `rw-worker`, `rw-studio`, `rw-core`, `rw-agents`, `rw-voice` or `rw-motion` has an HTTP client dependency (no `reqwest`, `ureq` or `hyper` in their own manifests or in the lock files of `rw-core`, `rw-agents`, `rw-voice` and `rw-motion`). The HTTP clients in the product source are in `rw-components` and `rw-publish`. Whether the Tauri runtime inside `reelwright.exe` uses `reqwest` itself is not determined (section 7).

## 5. Network destinations audit

**Method.** I searched `crates/` (every crate, shipped or not), `app/src-tauri`, `app/src`, `app/index.html`, `app/vite.config.ts`, `tools/release/` (`component-inventory.json`, `gen_release.mjs`, `src/`), `spikes/s5-components` and `spikes/s4-blender` for `http(s)://`, `ws(s)://` and bare hostnames, and read each hit. I also checked every Cargo manifest and lock file for HTTP client crates. Only `crates/rw-publish` has hostnames in code. The component hosts are data in the inventory and the catalog, because `crates/rw-components` has no URL in its code and fetches whatever an accepted catalog lists.

### 5.1 Hosts in the manifest (`permissions.domains`)

| Host | Where | Before | After |
|---|---|---|---|
| `deloresai.com` | `app/src-tauri/src/update_verify.rs` (`ORIGIN`) and `updates.rs`: the update check, approval requests and the approved installer download (`docs/UPDATER.md`) | no | **added** (the updater) |
| `huggingface.co` | `tools/release/component-inventory.json` lines 18, 24 (voice files) | yes | yes |
| `us.aws.cdn.hf.co` | Hugging Face redirect for the narrator model, measured 2026-11-25 by HEAD request (302 from huggingface.co, 2,959,055,504 bytes); region-dependent | no | added (measured) |
| `download.blender.org` | `component-inventory.json` lines 41, 46; `spikes/s5-components/blender.windows-x64.json` line 15 | yes | yes. Returns HTTP 403 to scripted clients |
| `mirrors.ocf.berkeley.edu` | `spikes/s5-components/blender.windows-x64.json` line 16 (signed fallback URL) | no | **added** |
| `mirror.clarkson.edu` | same file, line 17 | no | **added** |
| `github.com` | `component-inventory.json` line 57 (ffmpeg) | yes | yes |
| `release-assets.githubusercontent.com` | GitHub redirect for the ffmpeg archive, measured 2026-11-25 by HEAD request (302 from github.com, 119,467,219 bytes) | yes | yes (measured) |
| `cdn-lfs.hf.co`, `cas-bridge.xethub.hf.co`, `objects.githubusercontent.com` | assumed redirect targets; not seen in the measured chains | yes | removed 2026-11-25 |
| `www.googleapis.com` | `crates/rw-publish/src/youtube.rs` lines 9, 24, 42, 111; `oauth.rs` line 171 | no | **added** |
| `oauth2.googleapis.com` | `oauth.rs` lines 139, 285 | no | **added** |
| `api.linkedin.com` | LinkedIn identity, video and posting APIs | no | Direct member posting with the owner’s local registration |
| `api.instagram.com` | Instagram exchanges the authorization code with the local app registration after you consent | no | Conditional on a configured Instagram registration |
| `graph.instagram.com` | Token exchange and renewal, professional account identity, publishing quota, Reel creation, status, publication and result link | no | Conditional on a configured Instagram registration |
| `rupload.facebook.com` | Approved video bytes and upload authorization on the resumable Reel route | no | Conditional on a configured Instagram registration. Direct upload is unconfirmed live with Instagram Login |
| `www.linkedin.com` | `oauth.rs` line 140 (token); `linkedin.rs` line 61 (pre-signed upload under `/dms-uploads/`) | no | **added** |
| `api.anthropic.com` | no occurrence anywhere in the repo's code | yes | **removed** |
| `api.openai.com` | none | yes | **removed** |
| `chatgpt.com` | none | yes | **removed** |

**Why the three provider hosts were removed.** The repo contains no URL for them. The traffic is made by the user's own `claude` or `codex` program, whose real host list (sign-in, API and update hosts at Anthropic and OpenAI) cannot be read from this repo and is almost certainly longer than three entries. A short list would look exact and not be. The traffic is disclosed in prose instead (sections 4.2 and 4.9). If the lead prefers to declare them anyway, add them to `domains` in `component-inventory.json`, rerun `tools/release/gen_release.mjs`, and accept that I cannot vouch for the names.

### 5.2 Hosts found and deliberately not in the list

| Host | Where | Why not |
|---|---|---|
| `accounts.google.com` | `oauth.rs` line 43 | The sign-in page. The URL is shown for your browser to open after your Connect click, and Reelwright's process does not contact it |
| `www.linkedin.com/oauth/native-pkce/authorization` | `oauth.rs` line 45 | Same. The host is declared anyway for the other reasons above |
| `studio.youtube.com`, `x.com`, `www.tiktok.com`, `www.instagram.com`, `business.facebook.com`, `vimeo.com` | Manual composers in `types.rs` and Instagram sign-in in `oauth.rs` | Your browser opens these pages. Instagram also uses its website for login consent and the optional published Reel link |
| `www.youtube.com` | `youtube.rs` line 105 | Builds a result link string only |
| `docs.x.com` | `types.rs` line 185 | A source note inside a JSON string |
| `127.0.0.1:<port>` | `oauth.rs` line 50 | Loopback sign-in callback, not a destination |
| `api.github.com`, `www.gyan.dev` | `component-inventory.json` lines 63, 64 | Evidence pointers for people and the release tool. The app never fetches them |
| `github.com/delores88/reelwright` | `gen_release.mjs` line 385; `tools/release/src/marketplace.rs` line 63 | Release tooling and manifest metadata, not the app |
| `schema.tauri.app`, `localhost:1420`, `rwmedia.localhost` | `app/src-tauri/tauri.conf.json` lines 2, 8, 26 | Schema URL, development server, and the app's own local media host |
| Helper addresses you type | `crates/rw-bridge/src/net.rs`; `ssh.rs` lines 379, 463, 475 | IPv4 literals reached by SSH (default port 22). They are not domain names, and the manifest accepts only domain names |
| `developer.download.nvidia.com` | `docs/HARDWARE.md` only | Planned NVIDIA runtime download. No pin and no code |
| Microsoft WebView2 and Windows services | not our code | The web view's own behavior, not determinable from this repo |

## 6. Ship gates: what the text above needs to be true

State on `claude/ui-slice5` (main at `6f5a151` and later merged in). The listing describes the release the lead decided on; each gate below must be met, or the matching sentence cut, before upload.

| Gate | Sentence it protects | State now |
|---|---|---|
| G1 Engine programs reach the user | "narrates, renders and encodes on your own computer" | **Met in code.** `tools/release/engine-programs.json` stages rw, rw-agents, rw-agent-mcp, rw-voice, rw-motion and now rw-pronounce in `<install>\bin\`; the slice 4 package (bf2e7b0) proved the first five in the expanded installer. rw-pronounce is in the list but **no package has been built with it yet** |
| G2 First-launch download is wired | "On first launch Reelwright downloads the narrator voice model and ffmpeg: 3,118,262,289 bytes" | **Wired; no key needed.** The Get the film engine screen drives the bundled `rw-components.exe` (slice 4). Since 2026-11-25 its release build pins the catalog's SHA-256 instead of needing a publisher key and signature (docs/RELEASE-KEYS.md), and `package.ps1` proves the staged manager accepts the staged catalog and refuses a changed one. Not yet shown: a package built this way and a real first-launch download on a clean install |
| G3 Publishing sign-in | Offer direct posting only when the local registration and the account qualify | LinkedIn uses the owner’s standard registration and matching local secret. Public YouTube and Instagram installs offer guided export. Instagram byte upload remains unconfirmed with Instagram Login |
| G4 Blender decision | "Blender is not included" | **Decided: not included.** Removed from the manifest's `executableDownloads` and the text. The three Blender hosts remain in `permissions.domains` because the catalog still lists Blender as optional; delete them from `component-inventory.json` if the lead prefers |
| G5 Numbers in the description | "8 GB of memory and about 8 GB of free disk", "about 2.7 seconds per second of speech", "3,118,262,289 bytes" | Memory and disk are the manifest's existing `requirements`, not freshly measured. 2.7 s is measured on a 16-core Core Ultra 9 laptop (docs/HARDWARE.md). The byte count is the catalog's required parts |
| G6 Installer size | "The installer carries the app and its film engine" | The slice 4 package measured 15,094,959 bytes with five engine programs; rw-pronounce and the component manager add to it. The text gives no number |

## 7. What I could not determine

1. *(Settled since.)* **Where the component catalog comes from:** the installer (`bin\components\vendor.windows-x64.json`). It changes only with an app release, no host serves it, and `rw-components` has no URL of its own.
2. **The real redirect hosts** for Hugging Face and GitHub Releases. The four redirect entries come from the earlier release agent's expectation ("verify at first real download"). Nothing in this repo observed them.
3. **The Blender mirror list at release time.** The shipped catalog (`components/vendor.windows-x64.json`) lists download.blender.org and two mirrors for the optional Blender archive, which this release never requests. Re-check them before the app offers Blender.
4. **Undeclared files of the voice model.** The inventory pins `campplus.onnx` (28 MB, same host) and mentions `config.json`, `tokenizer.json` and others, but the manifest's `models` lists only `model.safetensors`. The app also needs the Charlotte anchor file (`UK_Charlotte_b3b81d99e2676f6e.json`), which no inventory entry or download covers. Whether these ship in the installer or are fetched is not decided anywhere I could find. If fetched, they need `models` entries, and I do not know the licenses of `campplus.onnx` or the anchor.
5. **Which hosts the Claude and Codex programs contact.** Not in this repo.
6. **Whether `reelwright.exe` uses the HTTP client that the Tauri crate pulls in** (`reqwest` appears under `tauri` in the root `Cargo.lock`). The app's own sources never call it and the window's policy blocks web access, but I did not inspect the linked binary.
7. *(Settled since.)* First launch opens the Get the film engine screen when the narrator's files or ffmpeg are missing; the user starts the download there (slice 4).
8. **Anything that needs a real account:** a live sign-in to Google or LinkedIn, a real upload, a real Claude or Codex run through the interface. None was possible overnight.
9. **The default Library folder on a clean PC.** It is `Videos\Reelwright` per `location.rs`. I did not test OneDrive-redirected Videos folders.

## 8. Validation

- The merged manifest (the `release-input.json` manifest plus placeholder repository, release and asset values) passed the Marketplace's own `manifestSchema` and `publicationArtworkIssues`. I ran them read-only from the pinned Marketplace checkout with the same Node call that `tools/release/src/marketplace.rs` uses. A negative check (300-character summary, malformed host) failed as expected.
- `tools/release/release-input.json` equals what `gen_release.mjs` writes from the template and inventory. I reproduced its manifest step with a script. I did not run the full generator, which needs a built installer.
- `cargo test` in `tools/release` and the secret scan results are in the lead's report.
- Slice 5 (no package build): `tools/release/manifest.template.json` and `release-input.json` carry the corrected description and feature notices word for word, ffmpeg is the only executable download, and `gen_release.mjs` computes the first-launch total from the signed catalog (3,118,262,289 bytes). `node --check` passed on `gen_release.mjs` and `provenance.mjs`; the Marketplace schema was not rerun on the changed text.

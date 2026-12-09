# Reaching render helpers on the same network and over the internet

**The owner, 2026-11-24:** "Keep the rtx bridge like ui. And features for managing it over the same network or internet."

**Source:** the RTX Bridge chat's answer of 2026-11-24, saved in full at `docs/inbox/codex-dgxbridge-71d07159-d11f-40fb-8e4f-403c99d80bf3.md`. It describes released RTX Bridge 0.6.4 (`dbc1e2c`).

## What RTX Bridge really does today
- **Its paired internet route exists only for the Spark,** a Linux machine running the link service. Windows and other added computers are **same-network only**, over pinned SSH.
- **There is no Windows version of the link service.** The Windows build of `sparkdev-link` is a client; its host commands refuse to run on Windows. Compiling it for Windows does not produce a usable host.
- **Its remote calls are short:** one small request with a 65-second limit. A render that runs for hours cannot be carried that way unchanged.
- **Relays are off by default.** Without a relay, two ordinary homes usually cannot reach each other. The free public relays are shared, rate-limited and have no uptime promise; their operator can see addresses, timing and traffic volume (the traffic itself stays encrypted); large media can be slow.
- **First pairing happens on the trusted local network,** with the owner approving on a phone.

So "the RTX Bridge way over the internet" for a Windows helper is new work, not a port.

## Decision: two steps

### Step 1 (first listing): same network, plus the internet through a private network
- **Same network:** as built. Pinned SSH, fingerprint confirmed by the owner, worker installed, jobs with live progress.
- **Find computers:** look for computers answering on the SSH port on this private network (at most 1,024 addresses, physical Ethernet and Wi-Fi only), plus typing a name or address. Before scanning, the app says: "Look for computers answering on the SSH port on this private network. Use this on networks you own or manage. You'll choose a computer and verify its identity before connecting." An open port proves nothing by itself; identity, sign-in and GPU are each checked afterwards.
- **Over the internet:** through a private network the user already runs between their computers, such as Tailscale, WireGuard or a company VPN. The helper is added by its private-network name or address, and everything else is identical: the same pinned identity, the same worker, the same jobs. No new protocol and no relay of ours.
  - The app explains this route in plain words and links to one set-up guide. It does not install or manage the private network.
  - The same helper can have both addresses. The app prefers the local one and falls back to the private-network one **only when the local address is unreachable**, never after an identity failure.
- **Managing helpers:**
  - **Pause and resume** stop and allow *new* jobs from this computer. Pausing does not stop a running job and does not revoke anyone's access.
  - **Check again** asks for a fresh observation. A failed check says what was seen; it cannot say the helper is switched off.
  - **Each helper shows its own evidence,** with stale values labeled: how it was last reached, when, GPU state, worker version. A drawn line on the map is not proof that a GPU is ready.
- **Long jobs over any route:** a dropped connection is reported as "result unknown" and reconciled by job id. A render is never silently restarted on another route.

### Step 2 (a later update): built-in pairing over the internet
Pair a helper once with a code, then reach it from anywhere with no private network. This needs, at least:
- a per-user link host on Windows helpers, with owner-only local control;
- Reelwright's own protocol for long jobs, output and cancel over that link;
- a relay service that DeloresAI pays for and supports, or an honest "best effort on free public relays" label;
- the proven pairing math reused unchanged (ticket derivation, six-digit code, device binding, expiry, attempt limits), tested against RTX Bridge's vectors;
- a security review before release.

It is not hours of work, and it adds a running cost. It should be built only after people are using Step 1.

## Still unverified
No Reelwright job has yet run off the local network. Step 1's internet route must be shown working once, with a helper reached through a private network from a different network, before the listing claims it.

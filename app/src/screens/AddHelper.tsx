// Add a helper: choose it, verify its identity, set it up. Adapted from RTX
// Bridge's Add a device wizard (ui/index.html lines 172-208 and ui/app.js
// lines 189-268 at dbc1e2c). What changed: there is no password step, because
// Reelwright references an SSH key the owner already has; and the third step
// tests the sign-in, detects the graphics card and installs the worker.
//
// The checkbox here is a courtesy. The rule it stands for is enforced in the
// backend: `helper_trust` observes the helper again and saves nothing unless
// it still presents the fingerprint sent with the request.
import { createSignal, For, Match, onCleanup, onMount, Show, Switch } from "solid-js";
import { createStore } from "solid-js/store";
import { asError, bridge, gigabytes, type BridgeError, type HelperDraft, type HelperProfile, type Preview } from "../bridge";
import { ErrorCard, Icon } from "../components/parts";

interface SetupRow {
  id: "signin" | "gpu" | "worker";
  label: string;
  state: "waiting" | "running" | "done" | "failed";
  detail: string;
}

export default function AddHelper(props: { onClose: (deferredEnrollment?: string) => void }) {
  let disposed = false;
  const [step, setStep] = createSignal<1 | 2 | 3>(1);
  const [form, setForm] = createStore({
    target: "",
    name: "",
    user: "",
    identity: "",
    address: "",
    port: "",
    importAlias: false,
    allowPublic: false,
  });
  const [nameTouched, setNameTouched] = createSignal(false);
  const [busy, setBusy] = createSignal<string | null>(null);
  const [error, setError] = createSignal<BridgeError | null>(null);
  const [preview, setPreview] = createSignal<Preview | null>(null);
  const [checked, setChecked] = createSignal(false);
  const [helper, setHelper] = createSignal<HelperProfile | null>(null);
  const [rows, setRows] = createStore<SetupRow[]>([
    { id: "signin", label: "Sign in", state: "waiting", detail: "" },
    { id: "gpu", label: "Detect the graphics card", state: "waiting", detail: "" },
    { id: "worker", label: "Install the worker", state: "waiting", detail: "" },
  ]);
  const finished = () => rows.every((row) => row.state === "done");
  const failedAt = () => rows.findIndex((row) => row.state === "failed");
  // Before installation starts, the Machines card must also defer its own GPU checks.
  const close = () => props.onClose(rows[2].state === "waiting" ? helper()?.enrollment : undefined);

  const draft = (): HelperDraft => ({
    name: form.name.trim() || form.target.trim(),
    target: form.target.trim(),
    user: form.user.trim() || null,
    identity_file: form.identity.trim() || null,
    lan_address: form.address.trim() || null,
    port: form.port.trim() ? Number(form.port) : null,
    import_alias: form.importAlias,
    allow_public: form.allowPublic,
  });
  const displayName = () => preview()?.resolved.name ?? (form.name.trim() || form.target.trim() || "the helper");

  async function readIdentity() {
    setBusy("Reading its identity…");
    setError(null);
    setChecked(false);
    try {
      setPreview(await bridge.preview(draft()));
      setStep(2);
    } catch (reason) {
      setError(asError(reason));
    } finally {
      setBusy(null);
    }
  }

  async function trust() {
    const seen = preview();
    if (!seen || !checked()) return;
    setBusy("Confirming its identity…");
    setError(null);
    try {
      setHelper(await bridge.trust(draft(), seen.fingerprint));
      setStep(3);
      void setUp(0);
    } catch (reason) {
      // Whatever went wrong, a confirmation given for the old reading is
      // void; the fingerprint has to be read and compared again.
      setChecked(false);
      setError(asError(reason));
    } finally {
      setBusy(null);
    }
  }

  async function setUp(from: number) {
    const saved = helper();
    if (!saved || disposed) return;
    setError(null);
    const steps: (() => Promise<string>)[] = [
      async () => {
        const result = await bridge.test(saved.id);
        return `${result.sign_in.os.label} · ${result.sign_in.os.hostname} · signed in in ${(result.sign_in.latency_ms / 1000).toFixed(1)} s`;
      },
      async () => {
        const updated = await bridge.detectGpu(saved.id);
        return updated.gpus.map((gpu) => `${gpu.name} · ${gigabytes(gpu.vram_total_mb)}`).join(", ");
      },
      async () => {
        // The enrollment this wizard just confirmed: if the id names another computer by now, nothing is installed.
        const updated = await bridge.installWorker(saved.id, saved.enrollment ?? "");
        return `Worker ${updated.worker?.version ?? ""} installed and checked`;
      },
    ];
    for (let index = from; index < steps.length; index++) {
      setRows(index, { state: "running", detail: "" });
      try {
        const detail = await steps[index]();
        if (disposed) return;
        setRows(index, { state: "done", detail });
      } catch (reason) {
        if (disposed) return;
        setRows(index, { state: "failed", detail: "" });
        setError(asError(reason));
        return;
      }
    }
  }

  const onKey = (event: KeyboardEvent) => {
    if (event.key === "Escape" && !busy()) close();
  };
  onMount(() => {
    document.addEventListener("keydown", onKey);
    document.querySelector<HTMLInputElement>("#helper-target")?.focus();
  });
  onCleanup(() => {
    disposed = true;
    document.removeEventListener("keydown", onKey);
  });

  return (
    <div class="scrim">
      <div class="dialog" role="dialog" aria-modal="true" aria-labelledby="add-helper-title" data-step={step()}>
        <header class="dialog-head">
          <div>
            <span class="eyebrow">Step {step()} of 3</span>
            <h2 id="add-helper-title">Add a helper</h2>
          </div>
          <button class="icon-button" type="button" aria-label="Close" disabled={busy() != null} onClick={close}>
            <Icon name="close" />
          </button>
        </header>
        <ol class="steps" aria-hidden="true">
          <For each={["Choose", "Verify its identity", "Set it up"]}>
            {(label, index) => (
              <li data-state={index() + 1 < step() ? "done" : index() + 1 === step() ? "current" : ""}>{label}</li>
            )}
          </For>
        </ol>

        <Switch>
          <Match when={step() === 1}>
            <form
              class="dialog-body"
              onSubmit={(event) => {
                event.preventDefault();
                void readIdentity();
              }}
            >
              <p class="lead">
                Which computer? Use an alias from your SSH config if it has one, or its name or address on your network.
              </p>
              <div class="form-grid">
                <label>
                  SSH alias, computer name or address
                  <input
                    id="helper-target"
                    name="target"
                    required
                    spellcheck={false}
                    autocomplete="off"
                    placeholder="renderpc or 192.168.1.20"
                    value={form.target}
                    onInput={(event) => {
                      setForm("target", event.currentTarget.value);
                      if (!nameTouched()) setForm("name", event.currentTarget.value);
                    }}
                  />
                </label>
                <label>
                  What to call it
                  <input
                    name="name"
                    maxlength="40"
                    autocomplete="off"
                    placeholder="RenderPC"
                    value={form.name}
                    onInput={(event) => {
                      setNameTouched(true);
                      setForm("name", event.currentTarget.value);
                    }}
                  />
                </label>
                <label>
                  Account on that computer
                  <input
                    name="user"
                    spellcheck={false}
                    autocomplete="off"
                    placeholder="From the alias, or type it"
                    value={form.user}
                    onInput={(event) => setForm("user", event.currentTarget.value)}
                  />
                </label>
                <label>
                  SSH key file (optional)
                  <input
                    name="identity"
                    spellcheck={false}
                    autocomplete="off"
                    placeholder="From the alias, or your default key"
                    value={form.identity}
                    onInput={(event) => setForm("identity", event.currentTarget.value)}
                  />
                </label>
              </div>
              <label class="check">
                <input
                  type="checkbox"
                  name="import-alias"
                  checked={form.importAlias}
                  onChange={(event) => setForm("importAlias", event.currentTarget.checked)}
                />
                <span>This is an entry in my SSH config: read its address, account and key from there.</span>
              </label>
              <details class="more">
                <summary>Address and port</summary>
                <div class="form-grid">
                  <label>
                    Address on your network
                    <input
                      name="address"
                      spellcheck={false}
                      autocomplete="off"
                      placeholder="Found from the name or alias"
                      value={form.address}
                      onInput={(event) => setForm("address", event.currentTarget.value)}
                    />
                  </label>
                  <label>
                    SSH port
                    <input
                      name="port"
                      inputmode="numeric"
                      pattern="[0-9]*"
                      placeholder="22"
                      value={form.port}
                      onInput={(event) => setForm("port", event.currentTarget.value)}
                    />
                  </label>
                </div>
                <label class="check">
                  <input
                    type="checkbox"
                    name="allow-public"
                    checked={form.allowPublic}
                    onChange={(event) => setForm("allowPublic", event.currentTarget.checked)}
                  />
                  <span>Allow a public address. Without this, only private-network addresses are used.</span>
                </label>
              </details>
              <p class="fine">
                Reelwright only keeps the path of your key file. It never opens, copies or shows the key itself.
              </p>
              <Show when={error()}>{(shown) => <ErrorCard error={shown()} />}</Show>
              <footer class="dialog-foot">
                <span class="muted" role="status">
                  {busy()}
                </span>
                <button class="button subtle" type="button" onClick={close}>
                  Cancel
                </button>
                <button class="button primary" type="submit" data-action="read-identity" disabled={busy() != null || !form.target.trim()}>
                  Next
                </button>
              </footer>
            </form>
          </Match>

          <Match when={step() === 2 && preview()}>
            {(seen) => (
              <div class="dialog-body">
                <p class="lead">
                  Before Reelwright signs in, make sure this really is {seen().resolved.name}. Nothing has been sent to
                  it yet.
                </p>
                <dl class="resolved">
                  <div>
                    <dt>Address</dt>
                    <dd class="mono">
                      {seen().resolved.lan_address}
                      {seen().resolved.port !== 22 ? `:${seen().resolved.port}` : ""}
                    </dd>
                  </div>
                  <div>
                    <dt>Account</dt>
                    <dd class="mono">{seen().resolved.user}</dd>
                  </div>
                  <div>
                    <dt>Key file</dt>
                    <dd class="mono">
                      {seen().resolved.identity_file ??
                        (seen().resolved.identity_candidates.length > 0
                          ? `from your SSH config: ${seen().resolved.identity_candidates[0]}`
                          : "your account's default SSH key")}
                    </dd>
                  </div>
                </dl>
                <Show when={seen().resolved.from_alias}>
                  <p class="fine">Read from the alias “{seen().resolved.target}” in your SSH config.</p>
                </Show>
                <div class="identity">
                  <span class="identity-label">
                    <Icon name="shield" />
                    {seen().resolved.name}'s fingerprint
                  </span>
                  <code id="helper-fingerprint">{seen().fingerprint}</code>
                  <p>
                    On {seen().resolved.name}, open a terminal and run
                    <code class="command">ssh-keygen -lf C:\ProgramData\ssh\ssh_host_ed25519_key.pub</code>
                    Compare the SHA256 fingerprint it prints with the one above. If they differ, stop: something else
                    is answering at that address.
                  </p>
                </div>
                <label class="check">
                  <input
                    type="checkbox"
                    name="confirm-fingerprint"
                    checked={checked()}
                    onChange={(event) => setChecked(event.currentTarget.checked)}
                  />
                  <span>I checked on {seen().resolved.name} itself that this fingerprint matches.</span>
                </label>
                <Show when={error()}>{(shown) => <ErrorCard error={shown()} />}</Show>
                <footer class="dialog-foot">
                  <span class="muted" role="status">
                    {busy()}
                  </span>
                  <button class="button subtle" type="button" disabled={busy() != null} onClick={() => setStep(1)}>
                    Back
                  </button>
                  <Show when={error()}>
                    <button class="button secondary" type="button" disabled={busy() != null} onClick={() => void readIdentity()}>
                      Read its identity again
                    </button>
                  </Show>
                  <button
                    class="button primary"
                    type="button"
                    data-action="trust"
                    disabled={busy() != null || !checked()}
                    onClick={() => void trust()}
                  >
                    Trust this helper
                  </button>
                </footer>
              </div>
            )}
          </Match>

          <Match when={step() === 3}>
            <div class="dialog-body">
              <p class="lead">
                {finished()
                  ? `${displayName()} is ready to take GPU work.`
                  : `${displayName()} is saved with its confirmed identity. Setting it up…`}
              </p>
              <ol class="setup">
                <For each={rows}>
                  {(row) => (
                    <li data-state={row.state} data-row={row.id}>
                      <span class="setup-mark">
                        <Show when={row.state === "done"}>
                          <Icon name="check" />
                        </Show>
                        <Show when={row.state === "failed"}>
                          <Icon name="alert" />
                        </Show>
                      </span>
                      <div>
                        <strong>{row.label}</strong>
                        <p class="muted">
                          {row.state === "running" ? "Working…" : row.state === "waiting" ? "Waiting" : row.detail}
                        </p>
                      </div>
                    </li>
                  )}
                </For>
              </ol>
              <Show when={error()}>{(shown) => <ErrorCard error={shown()} />}</Show>
              <footer class="dialog-foot">
                <span class="muted" role="status" />
                <Show when={failedAt() >= 0}>
                  <button class="button secondary" type="button" onClick={() => void setUp(failedAt())}>
                    Try again
                  </button>
                </Show>
                <button
                  class={`button ${finished() ? "primary" : "subtle"}`}
                  type="button"
                  data-action="done"
                  onClick={close}
                >
                  {finished() ? "Done" : "Finish later"}
                </button>
              </footer>
            </div>
          </Match>
        </Switch>
      </div>
    </div>
  );
}

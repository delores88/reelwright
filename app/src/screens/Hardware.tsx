// The Hardware check (crates/rw-hardware, S8) in plain words: what narrates,
// what renders, and what a driver update would change. Opened from Machines >
// Hardware check and from This computer's card. Nothing is installed or
// changed by it.
import { For, Show } from "solid-js";
import { Modal } from "../shell/dialogs";
import { hardware, runHardwareCheck, setHardware } from "../state/slice4";
import { I } from "../ui/icons";

export const openHardware = () => void runHardwareCheck();

export function HardwareDialog() {
  const v = () => hardware.verdict;
  return (
    <Modal
      title="Hardware check"
      sub="this computer"
      width={600}
      onClose={() => setHardware("open", false)}
      foot={
        <>
          <span class="faint">Nothing was installed or changed.</span>
          <span class="grow" />
          <button type="button" class="tbn ol" title="Look at this computer's processor, memory and graphics card again" onClick={() => void runHardwareCheck()} disabled={hardware.busy}>
            {hardware.busy ? "Checking…" : "Check again"}
          </button>
          <button type="button" class="pbn big" title="Close the hardware check (Esc)" onClick={() => setHardware("open", false)}>
            Done
          </button>
        </>
      }
    >
      <Show when={hardware.error}>
        {(e) => (
          <div class="callout err" role="alert">
            <I n="alert" s="s" />
            <span>
              <b>{e().title}.</b> {e().detail} <span class="muted">{e().fix}</span>
            </span>
          </div>
        )}
      </Show>
      <Show when={v()} fallback={<p class="muted">{hardware.busy ? "Looking at the graphics cards, the processor, memory and disk…" : ""}</p>}>
        {(v) => (
          <div class="hw" data-verdict={v().code} data-voice={v().voice_backend}>
            <p class="hwh">{v().headline}</p>
            <div class="hwrow">
              <span class="hwi">
                <I n="voice" s="s" />
              </span>
              <div>
                <b>Narration</b>
                <p data-narration>{v().narration}</p>
              </div>
            </div>
            <Show when={v().driver_update}>
              {(u) => (
                <div class="hwrow upd" data-driver-update>
                  <span class="hwi">
                    <I n="refresh" s="s" />
                  </span>
                  <div>
                    <b>What a driver update would change</b>
                    <p>{u()}</p>
                  </div>
                </div>
              )}
            </Show>
            <div class="hwrow">
              <span class="hwi">
                <I n="cube" s="s" />
              </span>
              <div>
                <b>Rendering</b>
                <p>{v().rendering}</p>
              </div>
            </div>
            <div class="hwg">
              <For each={v().graphics}>
                {(g) => (
                  <div class="hwgr">
                    <I n="chip" s="s" />
                    <span class="ell">
                      <b>{g.name}</b> <span class="muted">· {g.memory}</span>
                      <Show when={g.driver}>
                        <span class="faint"> · {g.driver}</span>
                      </Show>
                    </span>
                    <span class="grow" />
                    <span class="muted">{g.role}</span>
                  </div>
                )}
              </For>
            </div>
            <div class="hwf faint">
              <span>{v().processor}</span>
              <span>{v().memory}</span>
              <span>{v().disk}</span>
            </div>
          </div>
        )}
      </Show>
    </Modal>
  );
}

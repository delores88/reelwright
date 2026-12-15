// A take the app never finished (0.9.0): Reelwright closed or crashed while the camera or the
// screen was recording, and the take's part file is still in the film's recordings\.takes. When
// the film opens, this asks "A recording was cut off. Recover it?"; Recover makes what was
// recorded into the video Stop would have made, in Assets > recordings
// (rw_studio::capture::Takes::recover). A recording that can't be made into a video is named
// with where it is kept. Not now asks again the next time the film opens.
import { createEffect, createRoot, createSignal, For, on, Show } from "solid-js";
import { asError } from "../bridge";
import { inTauri, isPreview } from "../engine";
import { capture as api, type CutOff, type Saved } from "../engine/capture";
import { film } from "../state/film";
import { sizeText } from "../state/chat";
import { loadAssets } from "../state/assets";
import { tell } from "../shell/actions";
import { Modal } from "../shell/dialogs";
import { I } from "../ui/icons";
import { recovered } from "./capture-state";
import { Details } from "./CaptureDetails";

interface Offer {
  path: string;
  takes: CutOff[];
  working: boolean;
  /** What couldn't be made into a video, in the engine's words. */
  problems: { title: string; detail: string; fix: string; more?: string }[];
  saved: Saved[];
}
const [offer, setOffer] = createSignal<Offer | null>(null);

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
/** 2026-12-09-140512 as "Dec 9 at 2:05 PM". */
function when(stamp: string): string {
  const m = /^(\d{4})-(\d{2})-(\d{2})-(\d{2})(\d{2})/.exec(stamp);
  if (!m) return stamp;
  const h = Number(m[4]);
  return `${MONTHS[Number(m[2]) - 1] ?? m[2]} ${Number(m[3])} at ${h % 12 || 12}:${m[5]} ${h < 12 ? "AM" : "PM"}`;
}
const what = (t: CutOff) => (t.source === "camera" ? "the camera" : "the screen");

/** The film's cut-off takes, asked once each time a film opens. */
async function look(path: string) {
  const takes = await api.cutOff(path).catch(() => [] as CutOff[]);
  if (film.path !== path || !takes.length) return;
  setOffer({ path, takes, working: false, problems: [], saved: [] });
}

async function recover() {
  const o = offer();
  if (!o || o.working) return;
  setOffer({ ...o, working: true });
  const saved: Saved[] = [];
  const problems: Offer["problems"] = [];
  for (const t of o.takes) {
    try {
      saved.push(await api.recover(o.path, t.id));
    } catch (reason) {
      const e = asError(reason);
      problems.push({ title: e.title, detail: e.detail, fix: e.fix, more: e.more });
    }
  }
  if (saved.length) {
    const names = saved.map((s) => s.file.split("/").pop()).join(" and ");
    const said = `Recovered ${names} into Assets > recordings. ${saved.length > 1 ? "They aren't" : "It isn't"} on the edit: drag ${saved.length > 1 ? "them" : "it"} onto the timeline.`;
    recovered(o.path, saved, said);
    tell(said, "info", "click");
    void loadAssets(o.path);
  }
  // Every take made: done. Otherwise the dialog stays to say what couldn't be, and where it is.
  setOffer(problems.length ? { ...o, working: false, problems, saved } : null);
}

function close() {
  if (!offer()?.working) setOffer(null);
}

export function RecoverHost() {
  return (
    <Show when={offer()} keyed>
      {(o) => {
        const many = o.takes.length > 1;
        const ended = () => !!offer()?.problems.length;
        const title = ended()
          ? many
            ? "Not every recording could be recovered"
            : "The recording could not be recovered"
          : many
            ? `${o.takes.length} recordings were cut off. Recover them?`
            : "A recording was cut off. Recover it?";
        return (
          <Modal
            title={title}
            width={480}
            onClose={close}
            closeDisabled={offer()?.working}
            foot={
              <>
                <span class="grow" />
                <Show
                  when={!ended()}
                  fallback={
                    <button type="button" class="pbn big" data-recover-close onClick={close}>
                      Close
                    </button>
                  }
                >
                  <button type="button" class="tbn big pl" data-recover-later disabled={offer()?.working} title="Asks again the next time this film opens" onClick={close}>
                    Not now
                  </button>
                  <button type="button" class="pbn big" data-recover disabled={offer()?.working} onClick={() => void recover()}>
                    <I n="video" s="s" />
                    {offer()?.working ? "Recovering…" : many ? "Recover them" : "Recover it"}
                  </button>
                </Show>
              </>
            }
          >
            <div class="capcut">
              <Show
                when={!ended()}
                fallback={
                  <>
                    <Show when={offer()?.saved.length}>
                      <p>Recovered {offer()!.saved.map((s) => s.file.split("/").pop()).join(" and ")} into Assets &gt; recordings.</p>
                    </Show>
                    <For each={offer()?.problems}>
                      {(p) => (
                        <div class="callout" role="status" data-recover-problem>
                          <I n="alert" s="s" />
                          <span>
                            <b>{p.title}.</b> {p.detail} {p.fix}
                            <Details more={p.more} />
                          </span>
                        </div>
                      )}
                    </For>
                  </>
                }
              >
                <p>
                  Reelwright closed while {many ? "these were" : `it was recording ${what(o.takes[0])}`}, before Stop. Recover makes what was recorded into {many ? "videos" : "a video"} in
                  Assets &gt; recordings, as Stop would have.
                </p>
                <For each={o.takes}>
                  {(t) => (
                    <div class="captake" data-cut-off={t.id}>
                      <I n={t.source === "camera" ? "video" : "monitor"} s="s" />
                      <span class="ell">
                        <b>{t.source === "camera" ? "The camera" : "The screen"}</b>
                        <small>
                          Started {when(t.stamp)} · {sizeText(t.bytes)} recorded
                        </small>
                      </span>
                    </div>
                  )}
                </For>
                <p class="muted">Not now asks again the next time this film opens.</p>
              </Show>
            </div>
          </Modal>
        );
      }}
    </Show>
  );
}

// Each time a film opens: its cut-off takes, if any. Another film opening closes an offer for the last one.
createRoot(() => {
  if (!(inTauri() || isPreview())) return;
  createEffect(
    on(
      () => film.path,
      (p) => {
        if (offer() && !offer()!.working && offer()!.path !== p) setOffer(null);
        if (p) void look(p);
      },
    ),
  );
});

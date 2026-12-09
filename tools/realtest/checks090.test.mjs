// Tries realtest090-aiset's checks (checks090.mjs) on Finish files and film.json files written the right
// way and the wrong way, so a pass on the installed app means something.
//   node --test tools/realtest/checks090.test.mjs
import test from "node:test";
import assert from "node:assert/strict";
import * as c from "./checks090.mjs";

const HAND = -1.2;
const CHAT = { exposure: 0.6, contrast: 0.4 };
const ASK = { hand: HAND, chat: CHAT.exposure, label: "Exposure" };
const LINE = "Kept your Exposure at -1.20 EV: you set it by hand. Ask the chat to change it, or change it here.";

test("the chat's values, unlisted, pass; a value that isn't the chat's, or one listed as the user's, fails", () => {
  c.checkChatSet({ exposure: 0.3, contrast: 0.2, set_by_hand: [] }, { exposure: 0.3, contrast: 0.2 });
  c.checkChatSet({ exposure: 0.3, contrast: 0.2 }, { exposure: 0.3, contrast: 0.2 });
  assert.throws(() => c.checkChatSet({ exposure: 0, contrast: 0.2 }, { exposure: 0.3, contrast: 0.2 }), /exposure is 0, not the chat's 0.3/);
  assert.throws(() => c.checkChatSet({ exposure: 0.3, set_by_hand: ["exposure"] }, { exposure: 0.3 }), /listed as set by hand though only the chat set it/);
});

test("a value set by hand is listed and far from the chat's; unlisted, or the chat's own, fails", () => {
  assert.equal(c.checkByHand({ exposure: HAND, set_by_hand: ["exposure"] }, "exposure", [0.3, 0.6]), HAND);
  assert.throws(() => c.checkByHand({ exposure: HAND }, "exposure"), /isn't listed as set by hand/);
  assert.throws(() => c.checkByHand({ exposure: 0.31, set_by_hand: ["exposure"] }, "exposure", [0.3]), /too near the chat's 0.3/);
});

test("the keeper: put back and said is kept; the chat's value with nothing said is none; anything between throws", () => {
  assert.equal(c.keeperOutcome({ exposure: HAND, set_by_hand: ["exposure"] }, "exposure", ASK, LINE), "kept");
  assert.equal(c.keeperOutcome({ exposure: 0.6, set_by_hand: ["exposure"] }, "exposure", ASK, ""), "none");
  assert.throws(() => c.keeperOutcome({ exposure: HAND }, "exposure", ASK, ""), /says nothing about keeping it/);
  assert.throws(() => c.keeperOutcome({ exposure: 0.6 }, "exposure", ASK, LINE), /still the chat's 0.6/);
  assert.throws(() => c.keeperOutcome({ exposure: 0 }, "exposure", ASK, LINE), /neither the value set by hand/);
  assert.throws(() => c.keeperOutcome({ exposure: HAND }, "exposure", ASK, "Kept your Contrast at +20"), /not that it kept your Exposure/);
});

test("after the keeper: the user's value back and listed, the chat's other values taken; each wrong way fails", () => {
  const good = { exposure: HAND, contrast: 0.4, set_by_hand: ["exposure"] };
  c.checkKept(good, { kept: { exposure: HAND }, taken: { contrast: 0.4 } });
  assert.throws(() => c.checkKept({ ...good, exposure: 0.6 }, { kept: { exposure: HAND } }), /was not put back to -1.2/);
  assert.throws(() => c.checkKept({ ...good, set_by_hand: [] }, { kept: { exposure: HAND } }), /no longer listed/);
  assert.throws(() => c.checkKept({ ...good, contrast: 0.2 }, { taken: { contrast: 0.4 } }), /not the chat's 0.4/);
  assert.throws(() => c.checkKept({ ...good, set_by_hand: ["exposure", "contrast"] }, { taken: { contrast: 0.4 } }), /listed as set by hand though the chat set it/);
});

test("Let the AI set this: off the list with its value passes; still listed, or a changed value, fails", () => {
  c.checkReleased({ exposure: HAND, set_by_hand: [] }, "exposure", HAND);
  c.checkReleased({ exposure: HAND }, "exposure", HAND);
  assert.throws(() => c.checkReleased({ exposure: HAND, set_by_hand: ["exposure"] }, "exposure", HAND), /still listed/);
  assert.throws(() => c.checkReleased({ exposure: 0 }, "exposure", HAND), /changed the value/);
});

test("film.json with the switch off and listed passes; on, or off but not listed, fails", () => {
  c.checkSwitchOff({ aspect_ratio: "16:9", ai_sets_new_clips: false, set_by_hand: ["ai_sets_new_clips"] });
  assert.throws(() => c.checkSwitchOff({ ai_sets_new_clips: true, set_by_hand: ["ai_sets_new_clips"] }), /not false/);
  assert.throws(() => c.checkSwitchOff({ ai_sets_new_clips: false }), /doesn't list ai_sets_new_clips/);
  assert.throws(() => c.checkSwitchOff(null), /can't be read/);
});

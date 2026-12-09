// Which steps a real-app test (realtest070, realtest080) leaves out for its --skip arguments.

/**
 * Whether the --skip list (each lower-cased) leaves out step `n`, named `name`. A number skips that
 * step only, with or without the leading zero the run prints (6 or 06); anything else skips every
 * step whose name has it ("lufs", "0.5x"). A number used to match names too, so --skip 1 also left
 * out every step with a 1 in its name ("100%", "1080p").
 */
export function skips(list, n, name) {
  const lower = name.toLowerCase();
  return list.some((s) => (/^\d+$/.test(s) ? Number(s) === n : lower.includes(s)));
}

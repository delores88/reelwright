// Serves a video file to a page's route (page.route, context.route) the way a web server does: it
// answers a Range request with 206 Partial Content and just those bytes, so the <video> can seek.
// route.fulfill({ path }) sends the whole file as a 200 with no Accept-Ranges, and Chrome then lets
// that video seek only to 0 (its seekable range is [0, 0]): every seek the app made showed the
// first frame, while the clocks said otherwise.
//
//   import { serveVideo } from "./serve-video.mjs";
//   await page.route("**/preview-clip.mp4", serveVideo(CLIP));
import { readFileSync } from "node:fs";

/** A route handler that serves `file` with byte ranges. */
export function serveVideo(file, contentType = "video/mp4") {
  let body;
  return async (route) => {
    body ??= readFileSync(file);
    const size = body.length;
    const headers = { "content-type": contentType, "accept-ranges": "bytes" };
    // One range only, as a media element asks: "bytes=a-b", "bytes=a-" or the last n, "bytes=-n".
    const m = /^bytes=(\d*)-(\d*)$/.exec((route.request().headers().range ?? "").trim());
    if (!m || (m[1] === "" && m[2] === "")) return route.fulfill({ status: 200, headers, body });
    let start, end;
    if (m[1] === "") {
      start = Math.max(0, size - Number(m[2]));
      end = size - 1;
    } else {
      start = Number(m[1]);
      end = m[2] === "" ? size - 1 : Math.min(Number(m[2]), size - 1);
    }
    if (start >= size || start > end) return route.fulfill({ status: 416, headers: { "content-range": `bytes */${size}` }, body: "" });
    return route.fulfill({ status: 206, headers: { ...headers, "content-range": `bytes ${start}-${end}/${size}` }, body: body.subarray(start, end + 1) });
  };
}

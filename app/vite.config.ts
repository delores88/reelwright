import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";
import solid from "vite-plugin-solid";

// The browser preview (development only) may read the repository (the
// end-to-end receipt in spikes/ui-slice2) and any folders named in
// RW_PREVIEW_ALLOW, separated by semicolons (the end-to-end film's folder).
const repo = fileURLToPath(new URL("..", import.meta.url));
const allow = [repo, ...(process.env.RW_PREVIEW_ALLOW ?? "").split(";").filter(Boolean)];

// The app's content security policy allows scripts and styles from the app's
// own files only, so nothing is inlined: no data: assets, no inline scripts.
export default defineConfig({
  plugins: [solid()],
  clearScreen: false,
  server: { port: 1420, strictPort: true, fs: { allow } },
  build: {
    target: "es2022",
    outDir: "dist",
    assetsInlineLimit: 0,
    modulePreload: { polyfill: false },
  },
});

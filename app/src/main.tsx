/* @refresh reload */
import { render } from "solid-js/web";
import "./styles/brand-tokens.css";
import "./styles/tokens.css";
import "./styles/r2.css";
import "./styles/r2b.css";
import "./styles/r2c.css";
import "./theme.css";
import "./styles/machines.css";
import "./styles/shell.css";
import "./styles/slice2.css";
import "./styles/slice3.css";
import "./styles/slice4.css";
import "./styles/slice5.css";
import "./styles/updates.css";
import "./styles/wiring.css";
import "./styles/onboarding.css";
import "./styles/film02.css";
import "./styles/tray.css";
import "./styles/socials.css";
import "./styles/edit.css";
import "./styles/review.css";
import { installNativeFeel } from "./shell/native";

async function start() {
  // A desktop window, not a page: the app's own tooltips, no webview zoom, nothing dragged out (shell/native.ts).
  installNativeFeel();
  // The browser preview (Vite dev server, no Tauri) answers the app's
  // commands from fixtures so the interface can be checked headless. It is
  // compiled out of production builds.
  if (import.meta.env.DEV && !("__TAURI_INTERNALS__" in window)) {
    const { installPreview } = await import("./preview/install");
    installPreview();
  }
  const { default: App } = await import("./App");
  render(() => <App />, document.getElementById("root") as HTMLElement);
}
void start();

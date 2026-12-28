import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "./styles/tokens.css";
import { deferred } from "./components/Deferred";

const hash = window.location.hash;
if (["#mini", "#lyrics", "#tray", "#perf"].includes(hash)) {
  document.documentElement.dataset.overlay = "true";
}
const Root = deferred(() => hash === "#mini" || hash === "#lyrics"
  ? import("./components/FloatingPlayer").then(m=>m.FloatingPlayer)
  : hash === "#tray"
  ? import("./components/TrayMenuApp").then((m) => m.TrayMenuApp)
  : hash === "#perf"
    ? import("./components/PerfMonitorApp").then((m) => m.PerfMonitorApp)
    : import("./App").then((m) => m.App));

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <Root enabled />
  </StrictMode>,
);

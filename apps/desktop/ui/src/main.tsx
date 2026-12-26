import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "./styles/tokens.css";
import App from "./App";
import { PerfMonitorApp } from "./components/PerfMonitorApp";
import { TrayMenuApp } from "./components/TrayMenuApp";

const hash = window.location.hash;
const Root =
  hash === "#tray" ? TrayMenuApp : hash === "#perf" ? PerfMonitorApp : App;

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <Root />
  </StrictMode>,
);

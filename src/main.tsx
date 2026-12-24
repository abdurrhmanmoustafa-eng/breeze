import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { createRoot } from "react-dom/client";
import { Bar } from "./Bar";
import { Overlay } from "./Overlay";
import { Practice } from "./Practice";
import { Settings } from "./Settings";
import { type Hue, paint } from "./lib";
import "./styles.css";

const label = getCurrentWebviewWindow().label;
const kind = label.startsWith("overlay") ? "overlay" : label;
document.documentElement.dataset.window = kind;
// The practice window has no settings to ask; it is told its colour at the start.
const hue = (window as { BREEZE_HUE?: Hue }).BREEZE_HUE;
if (hue) paint(hue);
// Breeze is an app, not a page.
if (kind !== "settings") addEventListener("contextmenu", (e) => e.preventDefault());

createRoot(document.getElementById("root")!).render(
  kind === "overlay" ? <Overlay label={label} /> : kind === "bar" ? <Bar /> : kind === "practice" ? <Practice /> : <Settings />,
);

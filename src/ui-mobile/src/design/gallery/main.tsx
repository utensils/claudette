import React from "react";
import ReactDOM from "react-dom/client";
import "../../i18n";
import "../theme.css";
import { Gallery } from "./Gallery";

// Dev-only entry (gallery.html at the package root; vite build never bundles it).
// Query switches for review screenshots:
//   ?rem=53   root text size in px, emulating an iOS Dynamic Type size
//             (17 = default Large, 23 = xxxLarge, 53 = AX5, the largest)
//   ?safe=1   iPhone safe-area insets (47pt top, 34pt bottom)
const params = new URLSearchParams(window.location.search);
const rem = Number(params.get("rem"));
if (Number.isFinite(rem) && rem >= 10 && rem <= 80) {
  document.documentElement.style.fontSize = `${rem}px`;
}
if (params.get("safe") === "1") {
  document.documentElement.style.setProperty("--safe-top", "47px");
  document.documentElement.style.setProperty("--safe-bottom", "34px");
}

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <Gallery />
  </React.StrictMode>,
);

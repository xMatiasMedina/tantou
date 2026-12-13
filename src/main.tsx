import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { applyGlass } from "./glass";
import "./styles.css";

// Zoom belongs to the document, never to the whole window: the browser's page zoom is
// blocked here, while the viewers still get the Ctrl+wheel and pinch events to zoom pages.
window.addEventListener("wheel", (e) => e.ctrlKey && e.preventDefault(), { passive: false, capture: true });
window.addEventListener(
  "keydown",
  (e) => (e.ctrlKey || e.metaKey) && ["=", "+", "-", "0", "_"].includes(e.key) && e.preventDefault(),
  true,
);

applyGlass(window.__TANTOU_GLASS__);

const root = document.getElementById("root");
if (root) {
  ReactDOM.createRoot(root).render(
    <React.StrictMode>
      <App />
    </React.StrictMode>,
  );
}

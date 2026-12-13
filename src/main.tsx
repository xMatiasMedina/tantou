import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { applyGlass } from "./glass";
import "./styles.css";

applyGlass(window.__TANTOU_GLASS__);

const root = document.getElementById("root");
if (root) {
  ReactDOM.createRoot(root).render(
    <React.StrictMode>
      <App />
    </React.StrictMode>,
  );
}

import React from "react";
import ReactDOM from "react-dom/client";
import Indicator from "./Indicator";
import { isWindows } from "./TitleBar";
import "./theme.css";

// Its window is see-through on Windows only, so it's rounded only there.
if (isWindows()) document.body.classList.add("see-through");

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <Indicator />
  </React.StrictMode>,
);

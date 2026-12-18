import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "@db-studio/gis-agent-ui/styles.css";
import "./standalone.css";
import App from "./App";

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);

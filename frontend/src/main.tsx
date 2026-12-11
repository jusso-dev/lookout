import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { createBrowserRouter } from "react-router";
import { App } from "./App";
import { createQueryClient } from "./api/queryClient";
import { loadConfig } from "./config";
import { routes } from "./routes";
import "./styles/tokens.css";
import "./styles/base.css";
import "./styles/components.css";

const rootEl = document.getElementById("root");
if (!rootEl) throw new Error("Missing #root element");

// Config is read before first render; loadConfig never rejects.
const config = await loadConfig();
const router = createBrowserRouter(routes);

createRoot(rootEl).render(
  <StrictMode>
    <App config={config} queryClient={createQueryClient()} router={router} />
  </StrictMode>,
);

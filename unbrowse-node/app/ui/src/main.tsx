import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "@/components/quartz/styles.css";
import "./app.css";
import { QuartzPortalProvider } from "@/lib/quartz/portal";
import { App } from "./App";
import { NodeProvider } from "./node";

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <QuartzPortalProvider>
      <NodeProvider>
        <App />
      </NodeProvider>
    </QuartzPortalProvider>
  </StrictMode>,
);

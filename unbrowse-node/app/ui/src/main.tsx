import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "@/components/quartz/styles.css";
import "./app.css";
import { QuartzPortalProvider } from "@/lib/quartz/portal";
import { App } from "./App";

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <QuartzPortalProvider>
      <App />
    </QuartzPortalProvider>
  </StrictMode>,
);

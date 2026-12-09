import React from "react";
import ReactDOM from "react-dom/client";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import "@xyflow/react/dist/style.css";
import "katex/dist/katex.min.css";
import App from "./App";
import "./katex.css";

const queryClient = new QueryClient({
  defaultOptions: {
    queries: { refetchOnWindowFocus: false, staleTime: 60_000 },
  },
});


// Buttons in this app are activate-only — they never want keyboard focus.
// Cancelling mousedown's default on anything inside a <button> stops the
// browser from focusing it (click still fires from mouseup), so no focus
// ring ever appears from a click. Text inputs are unaffected.
document.addEventListener(
  "mousedown",
  (e) => {
    const t = e.target as HTMLElement | null;
    if (t?.closest("button")) e.preventDefault();
  },
  true,
);

// Trackpad pinch arrives as ctrl+wheel on Linux/Wayland (and as a real pinch
// gesture on macOS). Without this the browser zooms the whole webview before
// React Flow's pinch handler sees the event. preventDefault stops the page
// zoom but the event still propagates so React Flow can zoom its canvas.
window.addEventListener(
  "wheel",
  (e) => {
    if (e.ctrlKey) e.preventDefault();
  },
  { passive: false },
);
// Keyboard zoom shortcuts (Ctrl/Cmd +/-/0) — also browser-level, kill them
// here so they don't fight React Flow's "0" reset shortcut.
window.addEventListener("keydown", (e) => {
  if ((e.ctrlKey || e.metaKey) && ["=", "+", "-", "0"].includes(e.key)) {
    e.preventDefault();
  }
});

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <QueryClientProvider client={queryClient}>
      <App />
    </QueryClientProvider>
  </React.StrictMode>,
);

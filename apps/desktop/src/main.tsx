import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { ErrorBoundary, installGlobalErrorHandlers } from "./components/ErrorBoundary";
import { CallEndPrompt, CallPrompt } from "./components/MeetingsPage";
import "./styles/app.css";

installGlobalErrorHandlers();

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <ErrorBoundary scope="Moustache">
      {window.location.hash === "#call-prompt" ? (
        <CallPrompt />
      ) : window.location.hash === "#call-end" ? (
        <CallEndPrompt />
      ) : (
        <App />
      )}
    </ErrorBoundary>
  </StrictMode>,
);

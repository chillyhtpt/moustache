import { Component, type ErrorInfo, type ReactNode } from "react";
import { commands } from "../bindings";

type Props = {
  scope?: string;
  children: ReactNode;
  onReload?: () => void;
};

type State = {
  error: Error | null;
  componentStack: string | null;
  copied: boolean;
  resetNonce: number;
};

function safeLogFrontendError(message: string, stack: string | null, componentStack: string | null) {
  try {
    const p = commands.logFrontendError(message, stack, componentStack);
    void Promise.resolve(p).catch(() => {});
  } catch {
    // Ignore if invoked outside a Tauri runtime (e.g. unit tests).
  }
}

export function installGlobalErrorHandlers(): () => void {
  const onError = (ev: ErrorEvent) => {
    const message = ev.error instanceof Error ? ev.error.message : ev.message || "Uncaught window error";
    const stack = ev.error instanceof Error ? (ev.error.stack ?? null) : null;
    safeLogFrontendError(message, stack, "window.onerror");
  };
  const onRejection = (ev: PromiseRejectionEvent) => {
    const reason = ev.reason;
    const message =
      reason instanceof Error
        ? reason.message
        : typeof reason === "string"
          ? reason
          : "Unhandled promise rejection";
    const stack = reason instanceof Error ? (reason.stack ?? null) : null;
    safeLogFrontendError(message, stack, "window.onunhandledrejection");
  };
  window.addEventListener("error", onError);
  window.addEventListener("unhandledrejection", onRejection);
  return () => {
    window.removeEventListener("error", onError);
    window.removeEventListener("unhandledrejection", onRejection);
  };
}

export class ErrorBoundary extends Component<Props, State> {
  state: State = {
    error: null,
    componentStack: null,
    copied: false,
    resetNonce: 0,
  };

  static getDerivedStateFromError(error: Error): Partial<State> {
    return { error, copied: false };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    const compStack = info.componentStack ?? null;
    this.setState({ componentStack: compStack });
    safeLogFrontendError(
      error.message || String(error),
      error.stack ?? null,
      compStack,
    );
  }

  private handleCopy = async () => {
    const { error, componentStack } = this.state;
    const text = [
      `Scope: ${this.props.scope ?? "App"}`,
      `Error: ${error?.message ?? "Unknown error"}`,
      error?.stack ? `Stack:\n${error.stack}` : "",
      componentStack ? `Component Stack:${componentStack}` : "",
    ]
      .filter(Boolean)
      .join("\n\n");
    try {
      await navigator.clipboard?.writeText(text);
      this.setState({ copied: true });
      window.setTimeout(() => this.setState({ copied: false }), 2000);
    } catch {
      // Clipboard may be unavailable in headless tests.
    }
  };

  private handleReload = () => {
    this.setState((prev) => ({
      error: null,
      componentStack: null,
      copied: false,
      resetNonce: prev.resetNonce + 1,
    }));
    this.props.onReload?.();
  };

  render() {
    if (this.state.error) {
      return (
        <div className="page" role="alert">
          <div className="card stack">
            <div>
              <h2 className="card-title">Something went wrong in {this.props.scope ?? "Moustache"}</h2>
              <p className="small muted" style={{ marginTop: 6 }}>
                This view ran into a display error. Your recordings and transcripts are safe.
              </p>
            </div>
            <div className="banner error" style={{ marginBottom: 0 }}>
              <span className="small" style={{ wordBreak: "break-word" }}>
                {this.state.error.message || "Unexpected rendering error"}
              </span>
            </div>
            <div className="row" style={{ gap: 8, flexWrap: "wrap" }}>
              <button type="button" className="btn" onClick={() => void this.handleCopy()}>
                {this.state.copied ? "Copied" : "Copy Error"}
              </button>
              <button type="button" className="btn btn-primary" onClick={this.handleReload}>
                Reload View
              </button>
            </div>
          </div>
        </div>
      );
    }
    return <div key={this.state.resetNonce} style={{ display: "contents" }}>{this.props.children}</div>;
  }
}

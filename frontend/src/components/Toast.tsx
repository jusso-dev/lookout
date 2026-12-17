import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { t, type MessageKey } from "../i18n";
import { ToastContext, type ToastInput, type ToastItem } from "./toast-context";

const DEFAULT_DURATION = 6000;

/**
 * Toasts render into two live regions that exist from first paint, so
 * screen readers announce them: polite for success/info, assertive for
 * errors. Errors stay until dismissed.
 */
export function ToastProvider({ children }: { children: ReactNode }) {
  const [toasts, setToasts] = useState<ToastItem[]>([]);
  const nextId = useRef(1);
  const timers = useRef(new Map<number, ReturnType<typeof setTimeout>>());

  const dismiss = useCallback((id: number) => {
    setToasts((ts) => ts.filter((t) => t.id !== id));
    const timer = timers.current.get(id);
    if (timer) clearTimeout(timer);
    timers.current.delete(id);
  }, []);

  const push = useCallback(
    (input: ToastInput) => {
      const id = nextId.current++;
      setToasts((ts) => [...ts.slice(-4), { ...input, id }]);
      const duration = input.duration ?? (input.tone === "error" ? 0 : DEFAULT_DURATION);
      if (duration > 0) {
        timers.current.set(
          id,
          setTimeout(() => {
            dismiss(id);
          }, duration),
        );
      }
    },
    [dismiss],
  );

  useEffect(() => {
    const map = timers.current;
    return () => {
      for (const t of map.values()) clearTimeout(t);
      map.clear();
    };
  }, []);

  const api = useMemo(() => ({ push, dismiss }), [push, dismiss]);
  const polite = toasts.filter((t) => t.tone !== "error");
  const assertive = toasts.filter((t) => t.tone === "error");

  return (
    <ToastContext value={api}>
      {children}
      <div className="toast-viewport">
        <div role="status" aria-live="polite" aria-atomic="false" className="toast-region">
          {polite.map((t) => (
            <ToastView key={t.id} toast={t} onDismiss={dismiss} />
          ))}
        </div>
        <div role="alert" aria-live="assertive" aria-atomic="false" className="toast-region">
          {assertive.map((t) => (
            <ToastView key={t.id} toast={t} onDismiss={dismiss} />
          ))}
        </div>
      </div>
    </ToastContext>
  );
}

const TONE_LABEL: Record<ToastItem["tone"], MessageKey> = {
  success: "common.toastSuccess",
  error: "common.toastError",
  info: "common.toastInfo",
};

function ToastView({ toast, onDismiss }: { toast: ToastItem; onDismiss: (id: number) => void }) {
  return (
    <div className={`toast toast-${toast.tone}`}>
      <p className="toast-message">
        <strong>{t(TONE_LABEL[toast.tone])}:</strong> {toast.message}
      </p>
      <button
        type="button"
        className="toast-dismiss"
        aria-label={t("common.toastDismissAria")}
        onClick={() => {
          onDismiss(toast.id);
        }}
      >
        <span aria-hidden="true">×</span>
      </button>
    </div>
  );
}

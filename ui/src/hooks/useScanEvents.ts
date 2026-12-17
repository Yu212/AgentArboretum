import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { useQueryClient } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import type { ScanProgress } from "../chrome/ScanProgressBar";

/// Listens to startup scan + live watcher events and invalidates the relevant
/// react-query keys when data changes on disk.
export function useScanEvents(): {
  scanning: boolean;
  progress: ScanProgress | null;
} {
  const qc = useQueryClient();
  const [scanning, setScanning] = useState(true);
  const [progress, setProgress] = useState<ScanProgress | null>(null);

  useEffect(() => {
    const unlistens: Promise<UnlistenFn>[] = [
      listen<ScanProgress>("index:progress", (e) => {
        setProgress(e.payload);
        if (e.payload.done >= e.payload.total) setScanning(false);
      }),
      listen("index:done", () => {
        setScanning(false);
        setProgress(null);
        qc.invalidateQueries();
      }),
      listen("watcher:node-added", () => {
        qc.invalidateQueries({ queryKey: ["trees"] });
        qc.invalidateQueries({ queryKey: ["pinned-trees"] });
        qc.invalidateQueries({ queryKey: ["tree-view"] });
        qc.invalidateQueries({ queryKey: ["session-view"] });
        qc.invalidateQueries({ queryKey: ["node"] });
        qc.invalidateQueries({ queryKey: ["node-agents"] });
        qc.invalidateQueries({ queryKey: ["providers"] });
        qc.invalidateQueries({ queryKey: ["search"] });
      }),
      listen("watcher:file-removed", () => {
        qc.invalidateQueries({ queryKey: ["trees"] });
        qc.invalidateQueries({ queryKey: ["pinned-trees"] });
        qc.invalidateQueries({ queryKey: ["providers"] });
      }),
    ];
    return () => {
      unlistens.forEach((p) => p.then((fn) => fn()).catch(() => {}));
    };
  }, [qc]);

  return { scanning, progress };
}

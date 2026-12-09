import { ReactFlowProvider } from "@xyflow/react";
import { useDeferredValue, useEffect, useMemo } from "react";
import { Panel, PanelGroup, PanelResizeHandle } from "react-resizable-panels";
import type { TreeFilter } from "./api/tauri";
import { FilterBar } from "./chrome/FilterBar";
import { TreeList } from "./chrome/TreeList";
import { DetailPanel } from "./chrome/DetailPanel";
import { ScanProgressBar } from "./chrome/ScanProgressBar";
import { TitleBar } from "./chrome/TitleBar";
import { GraphCanvas } from "./graph/GraphCanvas";
import { useScanEvents } from "./hooks/useScanEvents";
import { useTreeListNav } from "./hooks/useTreeListNav";
import { useUi } from "./state/store";
import { C } from "./theme";
import { pathPatternError } from "./utils/pathFilter";

export default function App() {
  // Disable WebView native right-click menu (reload / inspect in dev).
  useEffect(() => {
    const handler = (e: MouseEvent) => e.preventDefault();
    document.addEventListener("contextmenu", handler);
    return () => document.removeEventListener("contextmenu", handler);
  }, []);

  const { scanning, progress } = useScanEvents();

  const providerFilter = useUi((s) => s.providerFilter);
  const daysWindow = useUi((s) => s.daysWindow);
  const cwdPattern = useUi((s) => s.cwdPattern);
  const deferredCwdPattern = useDeferredValue(cwdPattern);
  const selectedTreeId = useUi((s) => s.selectedTreeId);
  const selectedSessionId = useUi((s) => s.selectedSessionId);

  const filter: TreeFilter = useMemo(() => {
    const f: TreeFilter = {};
    if (providerFilter) f.provider = providerFilter;
    if (daysWindow > 0) f.since_ts = Date.now() - daysWindow * 86_400_000;
    if (
      deferredCwdPattern.trim() &&
      !pathPatternError(deferredCwdPattern)
    ) {
      f.cwd_pattern = deferredCwdPattern.trim();
    }
    return f;
  }, [providerFilter, daysWindow, deferredCwdPattern]);

  useTreeListNav(filter);

  return (
    <div style={{ display: "flex", flexDirection: "column", height: "100vh", width: "100vw" }}>
      <TitleBar />
      {scanning && progress && progress.total > 0 && (
        <ScanProgressBar progress={progress} />
      )}
      <PanelGroup
        direction="horizontal"
        autoSaveId="agent-arboretum-layout"
        style={{ flex: 1, minHeight: 0, width: "100%" }}
      >
        <Panel defaultSize={22} minSize={12} order={1}>
          <aside style={sidePanelStyle}>
            <FilterBar />
            <TreeList filter={filter} />
          </aside>
        </Panel>
        <PanelResizeHandle style={resizeHandle} />
        <Panel defaultSize={55} minSize={20} order={2}>
          <main style={{ position: "relative", background: C.bg, height: "100%" }}>
            {!selectedTreeId && (
              <div style={emptyStateStyle}>Pick a tree on the left.</div>
            )}
            {selectedTreeId && (
              <ReactFlowProvider>
                <GraphCanvas
                  treeId={selectedTreeId}
                  sessionId={selectedSessionId}
                />
              </ReactFlowProvider>
            )}
          </main>
        </Panel>
        <PanelResizeHandle style={resizeHandle} />
        <Panel defaultSize={23} minSize={15} order={3}>
          <aside style={detailPanelStyle}>
            <DetailPanel />
          </aside>
        </Panel>
      </PanelGroup>
    </div>
  );
}

const sidePanelStyle: React.CSSProperties = {
  background: C.bgPanel,
  padding: "12px 8px",
  overflow: "auto",
  display: "flex",
  flexDirection: "column",
  gap: 16,
  height: "100%",
  boxSizing: "border-box",
};

const detailPanelStyle: React.CSSProperties = {
  background: C.bgPanel,
  padding: 12,
  overflow: "hidden",
  display: "flex",
  flexDirection: "column",
  height: "100%",
  boxSizing: "border-box",
};

const resizeHandle: React.CSSProperties = {
  width: 4,
  background: C.bg,
  cursor: "col-resize",
};

const emptyStateStyle: React.CSSProperties = {
  position: "absolute",
  inset: 0,
  display: "grid",
  placeItems: "center",
  color: C.textDimmer,
  fontSize: 13,
};

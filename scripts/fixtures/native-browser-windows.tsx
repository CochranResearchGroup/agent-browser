import React from "react";
import { createRoot } from "react-dom/client";
import { CompactNativeWorkspace } from "@/components/compact-native-workspace";
import { NativeWindowViewport } from "@/components/native-window-viewport";
import { nativeWindowRows } from "@/lib/native-window-inventory";
import { fetchWorkspaceHandoffs } from "@/lib/dashboard-api";
import { useSelectedWorkspaceContext } from "@/hooks/use-selected-workspace-context";
import { useNativeBrowserWindows } from "@/hooks/use-native-browser-windows";

function Fixture() {
  const native = useNativeBrowserWindows();
  const owner = useSelectedWorkspaceContext(true, undefined, true);
  const rows = nativeWindowRows(native.windows, native.selectedKey, owner.managedWorkspace, owner.presenceCurrent);
  return <CompactNativeWorkspace nodes={owner.railNodes} tabs={owner.tabs} loadHandoffs={fetchWorkspaceHandoffs} selection={{ browserId: null, tabId: null }} userLabel="Synthetic operator"
    nativeWindows={rows} nativeSelection={native.selectedKey} nativeIssue={native.issue} onSelectNativeWindow={native.select}
    onLogout={() => {}} onRefresh={() => native.refresh(true)} loading={native.loading}>
    {native.selectedKey ? <NativeWindowViewport target={native.windows.find(window => window.key === native.selectedKey) ?? null} loading={native.loading} /> : <p>Select a browser window.</p>}
  </CompactNativeWorkspace>;
}
createRoot(document.getElementById("root")!).render(<Fixture />);

import React from "react";
import { createRoot } from "react-dom/client";
import { TeachDesktop } from "@/components/teach-desktop";

declare global {
  interface Window { teachFixture: {desktopId: string; tabId: string; site: string; slot: number; generation: number}; }
}
createRoot(document.getElementById("teaching-fixture")!).render(<TeachDesktop
  target={window.teachFixture}
  findFrame={() => document.querySelector("iframe[data-native-viewer-state=ready]")}
/>);

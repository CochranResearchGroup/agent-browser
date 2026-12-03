import { useState } from "react";
import { createRoot } from "react-dom/client";
import { CompactNativeWorkspace } from "@/components/compact-native-workspace";
import { ImReceiptsTakeControl } from "@/components/im-receipts-take-control";

function ControlFixture() {
  const [profileId, setProfileId] = useState("unrelated-profile");
  const [pending, setPending] = useState(false);
  return (
    <main>
      <label>
        Profile
        <select aria-label="Profile" value={profileId} disabled={pending} onChange={event => setProfileId(event.target.value)}>
          <option value="unrelated-profile">Unrelated</option>
          <option value="im-receipts-google-voice-personal-fixture">Personal Voice</option>
          <option value="im-receipts-google-voice-team-fixture">Team Voice</option>
        </select>
      </label>
      <button type="button" disabled={pending}>Open browser</button>
      <ImReceiptsTakeControl key={profileId} profileId={profileId} onPendingChange={setPending} />
    </main>
  );
}

const mounted = new URLSearchParams(window.location.search).has("mounted");
createRoot(document.getElementById("root")!).render(
  mounted ? (
    <CompactNativeWorkspace nodes={[]} tabs={[]} selection={{ browserId: null, tabId: null }}
      userLabel="Synthetic browser operator" onLogout={() => {}} onRefresh={async () => {}}>
      <p>Fixture browser workspace</p>
    </CompactNativeWorkspace>
  ) : <ControlFixture />,
);

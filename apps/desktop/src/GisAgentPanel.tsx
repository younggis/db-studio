import { useEffect, useMemo, useState } from "react";
import { GisAgentPanel as GisAgentPanelCore } from "@db-studio/gis-agent-ui";
import {
  createDesktopGisAgentTransport,
  isGisAgentPluginEnabled,
  subscribeGisAgentPluginEnabled,
} from "./gis-agent-plugin";

export default function GisAgentPanel({ active, initialOpen = false }: { active: boolean; initialOpen?: boolean }) {
  const [pluginEnabled, setPluginEnabled] = useState(isGisAgentPluginEnabled);
  const transport = useMemo(() => createDesktopGisAgentTransport(), []);

  useEffect(() => subscribeGisAgentPluginEnabled(setPluginEnabled), []);

  if (!pluginEnabled) return null;
  return (
    <GisAgentPanelCore
      active={active}
      initialOpen={initialOpen}
      transport={transport}
      mode="drawer"
      onImportToDatabase={(filePath, displayName) => {
        window.dispatchEvent(new CustomEvent("dbstudio:gis-import-file", { detail: { path: filePath, label: displayName } }));
      }}
    />
  );
}

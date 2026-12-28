import React, { useMemo } from "react";
import { HarnessPanel, type HarnessV2Transport } from "@db-studio/gis-agent-ui";

export const HarnessV2View: React.FC<{ sessionToken?: string }> = ({ sessionToken }) => {
  const transport = useMemo<HarnessV2Transport>(() => {
    const headers: Record<string, string> = { "content-type": "application/json" };
    if (sessionToken) headers["x-harness-session"] = sessionToken;

    const req = async <T,>(url: string, init?: RequestInit): Promise<T> => {
      const resp = await fetch(url, { ...init, headers: { ...headers, ...(init?.headers as Record<string, string>) } });
      const data = await resp.json();
      if (!resp.ok) {
        throw new Error(data?.error?.message || `HTTP ${resp.status}`);
      }
      return data as T;
    };

    return {
      capabilities: () => req("/api/harness/v2/capabilities"),
      bindFile: (filename) =>
        req("/api/harness/v2/resources", {
          method: "POST",
          body: JSON.stringify({ filename, content: "" }),
        }),
      prepare: (draft, bindings, catalogRevision) =>
        req("/api/harness/v2/runs", {
          method: "POST",
          body: JSON.stringify({ draft, bindings, catalogRevision }),
        }),
      command: (envelope) =>
        req(`/api/harness/v2/runs/${encodeURIComponent(envelope.runId)}/commands`, {
          method: "POST",
          body: JSON.stringify(envelope),
        }),
      snapshot: (runId) => req(`/api/harness/v2/runs/${encodeURIComponent(runId)}`),
      events: (runId, afterSeq) =>
        req(`/api/harness/v2/runs/${encodeURIComponent(runId)}/events?afterSeq=${afterSeq}`),
      openArtifact: async (runId, resourceId) => ({
        artifact: {
          id: resourceId,
          kind: "archive",
          label: resourceId,
          version: 1,
          completeness: "full",
          metadata: {},
        },
        url: `/api/harness/v2/runs/${encodeURIComponent(runId)}/artifacts/${encodeURIComponent(resourceId)}`,
      }),
    };
  }, [sessionToken]);

  return <HarnessPanel transport={transport} />;
};

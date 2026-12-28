import type {
  CapabilitiesResponse,
  CommandEnvelope,
  CommandReceipt,
  HarnessEvent,
  PlanDraft,
  ResourceKind,
  ResourceView,
  RunSnapshot,
  TaskMode,
} from "./protocol.generated";

export interface HarnessV2Transport {
  capabilities(): Promise<CapabilitiesResponse>;
  bindFile(filePath: string, kind?: ResourceKind): Promise<{ resource: ResourceView }>;
  prepare(
    draft: PlanDraft,
    bindings: Record<string, string>,
    catalogRevision?: number,
  ): Promise<RunSnapshot>;
  command(envelope: CommandEnvelope): Promise<{ receipt: CommandReceipt; snapshot?: RunSnapshot }>;
  snapshot(runId: string): Promise<RunSnapshot>;
  events(runId: string, afterSeq: number): Promise<{ events: HarnessEvent[] }>;
  openArtifact(runId: string, resourceId: string): Promise<{ artifact: ResourceView; url?: string; sizeBytes?: number }>;
  searchTools?(query: string, mode?: TaskMode): Promise<{ total: number; items: CapabilitiesResponse["tools"] }>;
}

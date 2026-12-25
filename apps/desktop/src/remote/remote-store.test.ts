import { describe, expect, it } from "vitest";
import { useRemoteStore } from "./remote-store";
import {
  defaultPortForProtocol,
  formatPermissions,
  joinRemotePath,
  parentRemotePath,
  parseRemoteError,
} from "./remote-bridge";

describe("remote-store & helpers", () => {
  it("manages tabs and active selection", () => {
    const store = useRemoteStore.getState();
    store.openTab({
      id: "t1",
      kind: "ssh",
      title: "Host 1",
      profileId: "p1",
      protocol: "ssh",
    });
    store.openTab({
      id: "t2",
      kind: "fs",
      title: "Host 1 Files",
      profileId: "p1",
      protocol: "sftp",
    });
    expect(useRemoteStore.getState().activeTabId).toBe("t2");
    useRemoteStore.getState().closeTab("t2");
    expect(useRemoteStore.getState().activeTabId).toBe("t1");
    useRemoteStore.getState().closeTab("t1");
    expect(useRemoteStore.getState().activeTabId).toBeNull();
  });

  it("tracks transfer progress and clears finished items", () => {
    const store = useRemoteStore.getState();
    store.upsertTransfer({
      transferId: "x1",
      direction: "upload",
      localPath: "/a",
      remotePath: "/b",
      bytesDone: 50,
      bytesTotal: 100,
      speedBps: 50,
      status: "running",
    });
    store.upsertTransfer({
      transferId: "x2",
      direction: "download",
      localPath: "/c",
      remotePath: "/d",
      bytesDone: 100,
      bytesTotal: 100,
      speedBps: 100,
      status: "done",
    });
    useRemoteStore.getState().clearFinishedTransfers();
    const t = useRemoteStore.getState().transfers;
    expect(t.x1).toBeDefined();
    expect(t.x2).toBeUndefined();
  });

  it("formats remote paths, ports, permissions and parses errors", () => {
    expect(defaultPortForProtocol("ssh")).toBe(22);
    expect(defaultPortForProtocol("ftps_implicit")).toBe(990);
    expect(formatPermissions(0o755)).toBe("rwxr-xr-x");
    expect(joinRemotePath("/", "var")).toBe("/var");
    expect(joinRemotePath("/var/log", "app.log")).toBe("/var/log/app.log");
    expect(parentRemotePath("/var/log")).toBe("/var");
    const parsed = parseRemoteError(
      JSON.stringify({ code: "HOST_KEY_UNKNOWN", message: "unknown", actualFingerprint: "SHA256:abc" }),
    );
    expect(parsed.code).toBe("HOST_KEY_UNKNOWN");
    expect(parsed.actualFingerprint).toBe("SHA256:abc");
  });
});

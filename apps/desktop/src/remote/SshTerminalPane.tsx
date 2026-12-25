import { useEffect, useRef, useState } from "react";
import { Button, Dropdown, Input, Tag, message } from "antd";
import { FolderOpen, RefreshCw, Search, Terminal as TerminalIcon, Trash2 } from "lucide-react";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { WebLinksAddon } from "@xterm/addon-web-links";
import "@xterm/xterm/css/xterm.css";
import {
  RemoteChannel,
  parseRemoteError,
  remoteApi,
  type RemoteSnippet,
  type SshOutputChunk,
} from "./remote-bridge";
import { useRemoteStore, type RemoteTab } from "./remote-store";

interface SshTerminalPaneProps {
  tab: RemoteTab;
  active: boolean;
  snippets: RemoteSnippet[];
  onOpenSftpFromSsh: (sshSessionId: string, profileId: string) => void;
}

const textEncoder = new TextEncoder();

export function SshTerminalPane({ tab, active, snippets, onOpenSftpFromSsh }: SshTerminalPaneProps) {
  const containerRef = useRef<HTMLDivElement>(null);
  const termRef = useRef<Terminal | null>(null);
  const fitRef = useRef<FitAddon | null>(null);
  const sessionIdRef = useRef<string | undefined>(tab.sshSessionId);
  const channelRef = useRef<RemoteChannel<SshOutputChunk> | null>(null);
  const updateTab = useRemoteStore((s) => s.updateTab);
  const setHostKeyPrompt = useRemoteStore((s) => s.setHostKeyPrompt);
  const [connected, setConnected] = useState(Boolean(tab.connected));
  const [connecting, setConnecting] = useState(false);
  const [searchText, setSearchText] = useState("");
  const [connectSeq, setConnectSeq] = useState(0);

  useEffect(() => {
    const el = containerRef.current;
    if (!el) return;

    const term = new Terminal({
      fontFamily: '"JetBrains Mono", "Cascadia Mono", Consolas, "Microsoft YaHei", monospace',
      fontSize: 13,
      lineHeight: 1.2,
      cursorBlink: true,
      scrollback: 5000, // Web edition threshold per spec
      theme: {
        background: "#0f172a",
        foreground: "#e2e8f0",
        cursor: "#38bdf8",
      },
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.loadAddon(new WebLinksAddon());
    term.open(el);
    fit.fit();
    termRef.current = term;
    fitRef.current = fit;

    const onDataSub = term.onData((text) => {
      const sid = sessionIdRef.current;
      if (!sid) return;
      const bytes = Array.from(textEncoder.encode(text));
      void remoteApi.sshWrite(sid, bytes);
    });

    const onSelectionSub = term.onSelectionChange(() => {
      const sel = term.getSelection();
      if (sel) {
        void navigator.clipboard?.writeText(sel).catch(() => {});
      }
    });

    const onContextMenu = (ev: MouseEvent) => {
      ev.preventDefault();
      void navigator.clipboard
        ?.readText()
        .then((clip) => {
          if (clip && sessionIdRef.current) {
            void remoteApi.sshWrite(sessionIdRef.current, Array.from(textEncoder.encode(clip)));
          }
        })
        .catch(() => {});
    };
    el.addEventListener("contextmenu", onContextMenu);

    let resizeTimer: number | undefined;
    const ro = new ResizeObserver(() => {
      window.clearTimeout(resizeTimer);
      resizeTimer = window.setTimeout(() => {
        try {
          fit.fit();
          const sid = sessionIdRef.current;
          if (sid) {
            void remoteApi.sshResize(sid, term.cols, term.rows);
          }
        } catch {
          // ignore fit race during unmount
        }
      }, 100);
    });
    ro.observe(el);

    return () => {
      window.clearTimeout(resizeTimer);
      ro.disconnect();
      el.removeEventListener("contextmenu", onContextMenu);
      onDataSub.dispose();
      onSelectionSub.dispose();
      channelRef.current?.close();
      if (sessionIdRef.current) {
        void remoteApi.sshClose(sessionIdRef.current);
      }
      term.dispose();
      termRef.current = null;
      fitRef.current = null;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tab.id]);

  useEffect(() => {
    if (active && fitRef.current && termRef.current) {
      try {
        fitRef.current.fit();
        termRef.current.focus();
      } catch {
        // ignore
      }
    }
  }, [active]);

  useEffect(() => {
    let cancelled = false;
    const term = termRef.current;
    if (!term) return;

    async function connect(acceptFingerprint?: string) {
      setConnecting(true);
      setConnected(false);
      channelRef.current?.close();
      const ch = new RemoteChannel<SshOutputChunk>((chunk) => {
        if (cancelled) return;
        if (chunk.data?.length) {
          term?.write(new Uint8Array(chunk.data));
        }
        if (chunk.closed) {
          setConnected(false);
          updateTab(tab.id, { connected: false, sshSessionId: undefined });
          sessionIdRef.current = undefined;
          term?.writeln("\r\n\x1b[33m[会话已断开]\x1b[0m");
        }
      });
      channelRef.current = ch;

      try {
        const res = await remoteApi.sshOpen(
          tab.profileId,
          term?.cols || 100,
          term?.rows || 30,
          ch,
          acceptFingerprint,
        );
        if (cancelled) {
          void remoteApi.sshClose(res.sessionId);
          return;
        }
        sessionIdRef.current = res.sessionId;
        setConnected(true);
        updateTab(tab.id, { connected: true, sshSessionId: res.sessionId });
        term?.focus();
      } catch (err) {
        ch.close();
        if (cancelled) return;
        const payload = parseRemoteError(err);
        if (
          (payload.code === "HOST_KEY_UNKNOWN" || payload.code === "HOST_KEY_MISMATCH") &&
          payload.actualFingerprint
        ) {
          setHostKeyPrompt({
            profileId: tab.profileId,
            host: payload.host ?? "",
            port: payload.port ?? 22,
            keyType: payload.keyType,
            expectedFingerprint: payload.expectedFingerprint,
            actualFingerprint: payload.actualFingerprint,
            mode: "ssh",
            pendingTabId: tab.id,
          });
        } else {
          term?.writeln(`\r\n\x1b[31m[连接失败] ${payload.message}\x1b[0m`);
          message.error(payload.message);
        }
      } finally {
        if (!cancelled) setConnecting(false);
      }
    }

    // Read optional trusted fingerprint passed via tab patch
    const pendingTrust = (tab as RemoteTab & { acceptedFingerprint?: string }).acceptedFingerprint;
    void connect(pendingTrust);

    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [connectSeq, tab.id, (tab as RemoteTab & { acceptedFingerprint?: string }).acceptedFingerprint]);

  function sendSnippet(snippet: RemoteSnippet) {
    const sid = sessionIdRef.current;
    if (!sid) {
      message.warning("终端未连接");
      return;
    }
    const payload = snippet.appendNewline ? `${snippet.command}\r` : snippet.command;
    void remoteApi.sshWrite(sid, Array.from(textEncoder.encode(payload)));
    termRef.current?.focus();
  }

  return (
    <div className="remote-terminal-wrap" style={{ display: active ? "flex" : "none" }}>
      {tab.environment === "prod" && (
        <div className="remote-env-banner">⚠ 生产环境终端 — 请谨慎执行写操作或删除命令</div>
      )}
      <div className="remote-toolbar">
        <Tag color={connected ? "success" : connecting ? "processing" : "default"} style={{ margin: 0 }}>
          {connected ? "已连接" : connecting ? "连接中..." : "已断开"}
        </Tag>
        <Button
          size="small"
          icon={<FolderOpen size={13} />}
          disabled={!connected || !sessionIdRef.current}
          onClick={() => {
            if (sessionIdRef.current) onOpenSftpFromSsh(sessionIdRef.current, tab.profileId);
          }}
        >
          打开 SFTP
        </Button>
        <Button
          size="small"
          icon={<RefreshCw size={13} />}
          onClick={() => setConnectSeq((n) => n + 1)}
        >
          重连
        </Button>
        <Button
          size="small"
          icon={<Trash2 size={13} />}
          onClick={() => termRef.current?.clear()}
        >
          清屏
        </Button>
        <Dropdown
          menu={{
            items: snippets.map((s) => ({
              key: s.id,
              label: `${s.name}`,
              onClick: () => sendSnippet(s),
            })),
          }}
        >
          <Button size="small" icon={<TerminalIcon size={13} />}>
            快捷命令
          </Button>
        </Dropdown>
        <Input
          size="small"
          placeholder="搜索缓冲文本..."
          prefix={<Search size={12} />}
          style={{ width: 170, marginLeft: "auto" }}
          value={searchText}
          onChange={(e) => setSearchText(e.target.value)}
        />
      </div>
      <div ref={containerRef} className="remote-terminal-canvas" />
    </div>
  );
}

// Phase 3 composition: a self-contained launcher for the two review-only GIS
// panels. It derives the active connection from the App's selected card (no
// separate dropdown), so there is exactly one connection selector visible.
import { useCallback, useEffect, useState } from "react";
import ReactDOM from "react-dom/client";
import { createPortal } from "react-dom";
import { useMonaco } from "@monaco-editor/react";
import { Dropdown, type MenuProps } from "antd";
import { WbToolButton } from "./workbench/Workbench";
import { Activity, AlarmClock, ArchiveRestore, BarChart3, Blocks, Braces, ChevronDown, Database, DatabaseZap, GitCompareArrows, ListTree, Map as MapIcon, Moon, PlayCircle, Printer, Radar, ScanSearch, Settings2, Share2, Shield, ShieldCheck, Sparkles, Sun, TableProperties, TerminalSquare } from "lucide-react";
import SpatialIndexPanel from "./SpatialIndexPanel";
import LayerHealthPanel from "./LayerHealthPanel";
import BackupPanel from "./BackupPanel";
import SchemaSyncPanel from "./SchemaSyncPanel";
import DataSyncPanel from "./DataSyncPanel";
import TableDesignerPanel from "./TableDesignerPanel";
import AutomationPanel from "./AutomationPanel";
import BiPanel from "./BiPanel";
import AiSettingsModal from "./AiSettingsModal";
import BasemapSettingsModal from "./BasemapSettingsModal";
import MapPrintModal from "./MapPrintModal";
import TeamDiagnosticsModal from "./TeamDiagnosticsModal";
import ErDiagramModal from "./ErDiagramModal";
import RbacModal from "./RbacModal";
import ExtendedObjectsModal from "./ExtendedObjectsModal";
import TransactionModal from "./TransactionModal";
import type { MapPrintLaunchContext } from "./map-print-types";
import type { DatabaseEngine } from "@db-studio/shared";
import { subscribeRootMutations } from "./dom-watch";
import { selectSelectedCardName, selectTopbar, useWorkbenchPage } from "./dom-watch-react";
import { useWorkspaceStore } from "./workspace-store";

interface ConnectionChoice { id: string; name: string; engine: DatabaseEngine }
type Panel = "spatial-index" | "layer-health" | "backup" | "schema-sync" | "data-sync" | "table-designer" | "automation" | "bi" | "ai-settings" | "basemap-settings" | "map-print" | "team-diagnostics" | "er-diagram" | "rbac" | "extended-objects" | "transaction" | null;

export function mountPhase3Launcher(): void {
  const host = document.createElement("div");
  host.id = "phase3-launcher-root";
  document.body.appendChild(host);
  ReactDOM.createRoot(host).render(<Phase3Launcher />);
}

export default function Phase3Launcher() {
  const [connections, setConnections] = useState<ConnectionChoice[]>([]);
  const [activeId, setActiveId] = useState<string>();
  const [panel, setPanel] = useState<Panel>(null);
  const [mapPrintContext, setMapPrintContext] = useState<MapPrintLaunchContext | null>(null);
  const [vectorPath, setVectorPath] = useState<string>();
  const [dark, setDark] = useState(false);
  const monaco = useMonaco();
  // Shared, frame-coalesced page state (dom-watch) instead of private
  // synchronous observers over #root / body.
  const topbar = useWorkbenchPage(selectTopbar);
  const selectedCardName = useWorkbenchPage(selectSelectedCardName);

  useEffect(() => {
    if (!monaco || !topbar) return;
    const root = topbar.closest(".shell");
    if (!root) return;
    const theme = dark ? "vs-dark" : "vs";
    const sync = (batch: { structural: boolean }) => {
      // Only new nodes can introduce an editor with the wrong theme.
      if (!batch.structural) return;
      if (root.querySelector(`.monaco-editor:not(.${theme})`)) monaco.editor.setTheme(theme);
    };
    return subscribeRootMutations(sync);
  }, [dark, monaco, topbar]);

  useEffect(() => {
    window.dbStudio.connections.list().then((items) => {
      const choices = items.map((item) => ({ id: item.id, name: item.name, engine: item.engine as DatabaseEngine }));
      setConnections(choices);
      setActiveId((current) => current ?? choices[0]?.id);
    }).catch(() => undefined);
  }, []);

  // Track the App's selected connection card (derived by the shared store).
  useEffect(() => {
    if (!selectedCardName) return;
    const match = connections.find((item) => selectedCardName.includes(item.name));
    if (match) setActiveId((current) => current === match.id ? current : match.id);
  }, [connections, selectedCardName]);

  const selected = connections.find((item) => item.id === activeId);

  const [schemas, setSchemas] = useState<string[]>([]);
  useEffect(() => {
    if (!activeId || !selected || selected.engine === "mongodb") { setSchemas([]); return; }
    window.dbStudio.database.schemas(activeId).then(setSchemas).catch(() => setSchemas([]));
  }, [activeId, selected?.engine]);

  function toggleTheme() {
    const next = !dark;
    setDark(next);
    document.documentElement.setAttribute("data-theme", next ? "dark" : "light");
    void window.dbStudio.windowMenu?.setDark(next);
  }

  async function openLayerHealth() {
    const path = await window.dbStudio.files.openVector();
    if (!path) return;
    setVectorPath(path);
    setPanel("layer-health");
  }

  const openSpatialIndex = useCallback(() => { if (activeId) setPanel("spatial-index"); }, [activeId]);
  const [moreOpen, setMoreOpen] = useState(false);

  const moreMenuItems: MenuProps["items"] = [
    { key: "spatial-harness", icon: <Sparkles size={14} />, label: "Spatial Harness" },
    { type: "divider" },
    { key: "ai-settings", icon: <Settings2 size={14} />, label: "模型设置" },
    { key: "basemap-settings", icon: <MapIcon size={14} />, label: "地图配置" },
    { key: "map-print", icon: <Printer size={14} />, label: "高清出图" },
    { type: "divider" },
    { key: "remote", icon: <TerminalSquare size={14} />, label: "远程终端/FTP" },
    { key: "netdiag", icon: <Radar size={14} />, label: "网络诊断" },
  ];

  const handleMoreMenuClick: MenuProps["onClick"] = ({ key }) => {
    setMoreOpen(false);
    if (key === "spatial-harness") {
      const current = useWorkspaceStore.getState().page;
      if (current === "remote" || current === "netdiag") {
        useWorkspaceStore.getState().setPage("query");
      }
      window.dispatchEvent(new CustomEvent("db-studio:open-spatial-harness"));
    } else if (key === "ai-settings") {
      setPanel("ai-settings");
    } else if (key === "basemap-settings") {
      setPanel("basemap-settings");
    } else if (key === "map-print") {
      setMapPrintContext(null);
      setPanel("map-print");
    } else if (key === "remote") {
      useWorkspaceStore.getState().setPage("remote");
    } else if (key === "netdiag") {
      useWorkspaceStore.getState().setPage("netdiag");
    }
  };

  useEffect(() => {
    const openAiSettings = () => setPanel("ai-settings");
    const openBasemapSettings = () => setPanel("basemap-settings");
    const openMapPrint = (event: Event) => {
      const detail = (event as CustomEvent<MapPrintLaunchContext | null | undefined>).detail ?? null;
      setMapPrintContext(detail);
      setPanel("map-print");
    };
    window.addEventListener("db-studio:open-ai-settings", openAiSettings);
    window.addEventListener("db-studio:open-basemap-settings", openBasemapSettings);
    window.addEventListener("db-studio:open-map-print", openMapPrint);
    return () => {
      window.removeEventListener("db-studio:open-ai-settings", openAiSettings);
      window.removeEventListener("db-studio:open-basemap-settings", openBasemapSettings);
      window.removeEventListener("db-studio:open-map-print", openMapPrint);
    };
  }, []);

  return (
    <>
      {topbar && createPortal(
      <nav className="phase3-launcher" aria-label="数据库工具">
          <span className="phase3-tool-group" role="group" aria-label="诊断工具">
          <WbToolButton ariaLabel="切换主题" tooltip={dark ? "切换浅色主题" : "切换深色护眼主题"} icon={dark ? <Sun size={14} /> : <Moon size={14} />} onClick={toggleTheme} />
          <WbToolButton ariaLabel="索引诊断" tooltip="查看当前连接的表空间索引建议（只展示不执行）" icon={<ScanSearch size={14} />} disabled={!activeId} onClick={openSpatialIndex} />
          <WbToolButton ariaLabel="图层体检" tooltip="选择矢量文件并做导入前体检" icon={<Activity size={14} />} onClick={() => void openLayerHealth()} />
          </span>
          <span className="phase3-tool-divider" aria-hidden="true" />
          <span className="phase3-tool-group" role="group" aria-label="数据库治理">
          <WbToolButton label="权限" ariaLabel="RBAC 权限矩阵" tooltip="管理数据库角色与表级 GRANT / REVOKE 权限" icon={<Shield size={14} />} disabled={!activeId || selected?.engine === "mongodb"} onClick={() => setPanel("rbac")} />
          <WbToolButton label="对象" ariaLabel="扩展对象" tooltip="查看扩展、触发器、序列、自定义类型与事件" icon={<Blocks size={14} />} disabled={!activeId || selected?.engine === "mongodb"} onClick={() => setPanel("extended-objects")} />
          <WbToolButton label="事务" ariaLabel="手动事务控制" tooltip="BEGIN / COMMIT / ROLLBACK / SAVEPOINT 手动事务面板" icon={<PlayCircle size={14} />} disabled={!activeId || selected?.engine === "mongodb"} onClick={() => setPanel("transaction")} />
          <WbToolButton label="ER图" ariaLabel="ER 实体关系图" tooltip="查看当前 Schema 表结构与外键关系图" icon={<Share2 size={14} />} disabled={!activeId || selected?.engine === "mongodb"} onClick={() => setPanel("er-diagram")} />
          <WbToolButton label="片段" ariaLabel="代码片段库" tooltip="SQL / DSL 常用代码片段库" icon={<Braces size={14} />} disabled={!activeId} onClick={() => window.dispatchEvent(new CustomEvent("db-studio:open-snippets"))} />
          <WbToolButton label="会话" ariaLabel="活动会话监控" tooltip="实时会话监控与终止查询" icon={<Database size={14} />} disabled={!activeId} onClick={() => window.dispatchEvent(new CustomEvent("db-studio:open-sessions"))} />
          <WbToolButton label="执行计划" ariaLabel="执行计划" tooltip="分析当前 SQL 的执行计划与扫描警告" icon={<ListTree size={14} />} disabled={!activeId} onClick={() => window.dispatchEvent(new CustomEvent("db-studio:open-explain"))} />
          </span>
          <span className="phase3-tool-divider" aria-hidden="true" />
          <span className="phase3-tool-group" role="group" aria-label="数据管理">
          <WbToolButton label="备份" ariaLabel="备份恢复" tooltip="逻辑备份与 SQL 恢复" icon={<ArchiveRestore size={14} />} disabled={!activeId || selected?.engine === "mongodb"} onClick={() => setPanel("backup")} />
          <WbToolButton ariaLabel="结构同步" tooltip="对比两个 Schema 的结构差异并同步" icon={<GitCompareArrows size={14} />} disabled={!activeId || selected?.engine === "mongodb"} onClick={() => setPanel("schema-sync")} />
          <WbToolButton ariaLabel="数据同步" tooltip="跨库同步表数据（替换或追加）" icon={<DatabaseZap size={14} />} disabled={!activeId || selected?.engine === "mongodb"} onClick={() => setPanel("data-sync")} />
          <WbToolButton label="表设计" ariaLabel="表设计器" tooltip="可视化建表与改表 DDL" icon={<TableProperties size={14} />} disabled={!activeId || selected?.engine === "mongodb"} onClick={() => setPanel("table-designer")} />
          </span>
          <span className="phase3-tool-divider" aria-hidden="true" />
          <span className="phase3-tool-group" role="group" aria-label="自动化和分析">
          <WbToolButton label="自动化" ariaLabel="自动化调度" tooltip="定时备份与 SQL 任务" icon={<AlarmClock size={14} />} onClick={() => setPanel("automation")} />
          <WbToolButton label="图表" ariaLabel="BI 图表" tooltip="查询结果图表与仪表盘" icon={<BarChart3 size={14} />} onClick={() => setPanel("bi")} />
          <WbToolButton label="审计与诊断" ariaLabel="安全审计与团队配置" tooltip="查看操作审计日志、导出/导入脱敏团队配置包、一键导出诊断包" icon={<ShieldCheck size={14} />} onClick={() => setPanel("team-diagnostics")} />
          <Dropdown
            menu={{ items: moreMenuItems, onClick: handleMoreMenuClick }}
            trigger={["click"]}
            placement="bottomRight"
            open={moreOpen}
            onOpenChange={setMoreOpen}
          >
            <button
              type="button"
              title="展开更多工具（Spatial Harness、模型设置、地图配置、高清出图、远程终端/FTP、网络诊断）"
              aria-label="更多工具"
              aria-expanded={moreOpen}
              className={`wb-tool-btn phase3-more-btn${moreOpen || panel === "ai-settings" || panel === "basemap-settings" || panel === "map-print" ? " is-active" : ""}`}
            >
              <span>更多</span>
              <ChevronDown size={13} />
            </button>
          </Dropdown>
          </span>
      </nav>, topbar)}

      {panel === "spatial-index" && (
        <SpatialIndexPanel
          open
          onClose={() => setPanel(null)}
          connectionId={activeId}
          engine={selected?.engine}
          schemas={schemas}
        />
      )}
      {panel === "layer-health" && (
        <LayerHealthPanel
          open
          onClose={() => setPanel(null)}
          filePath={vectorPath}
        />
      )}
      {panel === "backup" && (
        <BackupPanel
          open
          onClose={() => setPanel(null)}
          connectionId={activeId}
          connectionName={selected?.name}
        />
      )}
      {panel === "schema-sync" && (
        <SchemaSyncPanel
          open
          onClose={() => setPanel(null)}
          activeId={activeId}
        />
      )}
      {panel === "data-sync" && (
        <DataSyncPanel
          open
          onClose={() => setPanel(null)}
          activeId={activeId}
        />
      )}
      {panel === "table-designer" && (
        <TableDesignerPanel
          open
          onClose={() => setPanel(null)}
          activeId={activeId}
        />
      )}
      {panel === "automation" && <AutomationPanel open onClose={() => setPanel(null)} />}
      {panel === "bi" && <BiPanel open onClose={() => setPanel(null)} />}
      {panel === "ai-settings" && (
        <AiSettingsModal
          open
          onClose={() => setPanel(null)}
          onSaved={() => window.dispatchEvent(new CustomEvent("db-studio:ai-settings-changed"))}
        />
      )}
      {panel === "basemap-settings" && (
        <BasemapSettingsModal
          open
          onClose={() => setPanel(null)}
        />
      )}
      {panel === "map-print" && (
        <MapPrintModal
          open
          launchContext={mapPrintContext}
          onClose={() => { setPanel(null); setMapPrintContext(null); }}
        />
      )}
      {panel === "team-diagnostics" && (
        <TeamDiagnosticsModal
          open
          onClose={() => setPanel(null)}
        />
      )}
      {panel === "er-diagram" && (
        <ErDiagramModal
          open
          connectionId={activeId}
          connectionName={selected?.name}
          schemas={schemas}
          onClose={() => setPanel(null)}
        />
      )}
      {panel === "rbac" && (
        <RbacModal
          open
          connectionId={activeId}
          connectionName={selected?.name}
          engine={selected?.engine}
          schemas={schemas}
          onClose={() => setPanel(null)}
        />
      )}
      {panel === "extended-objects" && (
        <ExtendedObjectsModal
          open
          connectionId={activeId}
          connectionName={selected?.name}
          engine={selected?.engine}
          onClose={() => setPanel(null)}
        />
      )}
      {panel === "transaction" && (
        <TransactionModal
          open
          connectionId={activeId}
          connectionName={selected?.name}
          engine={selected?.engine}
          onClose={() => setPanel(null)}
        />
      )}
    </>
  );
}

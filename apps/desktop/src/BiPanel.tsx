// BI workspace: design a chart from SQL results and save widgets to a dashboard.
import { useEffect, useMemo, useRef, useState } from "react";
import { Alert, Button, Drawer, Input, Select, Space, Tabs, Typography, message } from "antd";
import { BarChart3, Play, RefreshCw, Save, Trash2 } from "lucide-react";
import type { DatabaseEngine, QueryResult } from "@db-studio/shared";
import { prepareChartData, type Aggregation, type ChartData, type ChartType } from "@db-studio/shared/chart-data";
import MiniChart from "./MiniChart";
import { WbTabContainer, WbToolButton } from "./workbench/Workbench";

const { Text } = Typography;

type Widget = {
  id: string; title: string; type: string; connectionId: string; sql: string;
  xField: string; yFields: string[]; aggregation: string; createdAt: string;
};
const EMPTY_CHART: ChartData = { labels: [], series: [] };

const CHART_TYPES: Array<{ value: ChartType; label: string }> = [
  { value: "bar", label: "柱状" }, { value: "line", label: "折线" },
  { value: "area", label: "面积" }, { value: "pie", label: "饼图" }, { value: "scatter", label: "散点" },
];

export default function BiPanel({ open, onClose }: { open: boolean; onClose: () => void }) {
  const [connections, setConnections] = useState<Array<{ id: string; name: string; engine: DatabaseEngine }>>([]);
  const [connectionId, setConnectionId] = useState("");
  const [sql, setSql] = useState("SELECT 1 AS category, 2 AS value");
  const [columns, setColumns] = useState<string[]>([]);
  const [rows, setRows] = useState<Array<Record<string, unknown>>>([]);
  const [preview, setPreview] = useState<QueryResult["preview"]>();
  const [xField, setXField] = useState("");
  const [yFields, setYFields] = useState<string[]>([]);
  const [chartType, setChartType] = useState<ChartType>("bar");
  const [aggregation, setAggregation] = useState<Aggregation>("none");
  const [title, setTitle] = useState("");
  const [busy, setBusy] = useState(false);
  const [activeTab, setActiveTab] = useState<"design" | "dashboard">("design");
  const [widgets, setWidgets] = useState<Widget[]>([]);
  const [dashboardData, setDashboardData] = useState<Record<string, ChartData>>({});
  const [dashboardErrors, setDashboardErrors] = useState<Record<string, string>>({});
  const [refreshing, setRefreshing] = useState(false);
  const dashboardRevision = useRef(0);

  useEffect(() => {
    if (!open) return;
    window.dbStudio.connections.list().then((items) => {
      const sqlConns = items.filter((item) => item.engine !== "mongodb")
        .map((item) => ({ id: item.id, name: item.name, engine: item.engine as DatabaseEngine }));
      setConnections(sqlConns);
      setConnectionId((current) => current || sqlConns[0]?.id || "");
    }).catch(() => undefined);
  }, [open]);

  useEffect(() => {
    if (!open || activeTab !== "dashboard") return;
    void refreshDashboard();
    return () => { dashboardRevision.current++; };
  }, [open, activeTab]);

  async function runQuery() {
    const activeConnection = connectionId || connections[0]?.id;
    if (!activeConnection || !sql.trim()) { message.warning("请选择连接并填写 SQL。"); return; }
    if (!connectionId) setConnectionId(activeConnection);
    setBusy(true);
    try {
      const result = await window.dbStudio.database.query(activeConnection, sql, [], undefined, { preview: true });
      const nextX = result.columns.includes(xField) ? xField : result.columns[0] ?? "";
      setRows(result.rows);
      setPreview(result.preview);
      setColumns(result.columns);
      setXField(nextX);
      setYFields((current) => {
        const valid = current.filter((field) => result.columns.includes(field));
        if (valid.length) return valid;
        return result.columns.filter((field) => field !== nextX).slice(0, 3);
      });
      if (!result.rows.length) message.info("查询成功，但没有返回行。");
    } catch (error) { message.error(error instanceof Error ? error.message : "查询失败。"); }
    finally { setBusy(false); }
  }

  const { chartData, chartError } = useMemo(() => {
    const omittedRows = new Set(preview?.omittedFields?.filter(([, fields]) =>
      fields.includes(xField) || (aggregation !== "count" && yFields.some((field) => fields.includes(field))),
    ).map(([index]) => index));
    try {
      const source = omittedRows.size ? rows.filter((_, index) => !omittedRows.has(index)) : rows;
      return { chartData: prepareChartData(source, xField, yFields, aggregation) };
    } catch (error) {
      return { chartData: EMPTY_CHART, chartError: String(error) };
    }
  }, [rows, xField, yFields, aggregation, preview]);

  async function saveWidget() {
    if (!title.trim() || !yFields.length) { message.warning("请填写标题并至少选择一个数值字段。"); return; }
    setBusy(true);
    try {
      setWidgets(await window.dbStudio.bi.save({
        title: title.trim(), type: chartType, connectionId, sql,
        xField, yFields, aggregation,
      }));
      message.success("图表已保存到仪表盘");
      setTitle("");
    } catch (error) { message.error(error instanceof Error ? error.message : "保存失败。"); }
    finally { setBusy(false); }
  }

  async function refreshDashboard() {
    const revision = ++dashboardRevision.current;
    setRefreshing(true);
    setDashboardErrors({});
    try {
      const list = await window.dbStudio.bi.list();
      if (revision !== dashboardRevision.current) return;
      setWidgets(list);
      for (const widget of list) {
        if (revision !== dashboardRevision.current) return;
        try {
          const data = await window.dbStudio.bi.chart(widget.id);
          if (revision === dashboardRevision.current) setDashboardData((current) => ({ ...current, [widget.id]: data }));
        } catch (error) {
          if (revision === dashboardRevision.current) setDashboardErrors((current) => ({ ...current, [widget.id]: String(error) }));
        }
      }
    } catch (error) {
      if (revision === dashboardRevision.current) message.error(String(error));
    } finally {
      if (revision === dashboardRevision.current) setRefreshing(false);
    }
  }

  async function removeWidget(id: string) {
    setWidgets(await window.dbStudio.bi.remove(id));
    setDashboardData((current) => { const next = { ...current }; delete next[id]; return next; });
  }

  return (
    <Drawer
      title="BI 图表 / 仪表盘"
      width={1040}
      open={open}
      onClose={onClose}
      maskClosable={true}
      keyboard={true}
      rootClassName="wb-app-drawer bi-drawer"
    >
      <div className="bi-panel">
        <p className="bi-panel-intro">从查询结果设计图表，保存到仪表盘后可在任意连接上刷新查看。</p>
        <WbTabContainer activeKey={activeTab} onChange={(key) => setActiveTab(key as "design" | "dashboard")} items={[
          {
            key: "design",
            label: "图表设计",
            children: (
              <div className="bi-design">
                <section className="bi-card">
                  <header className="bi-card-head"><span>数据源</span><small>选择连接并运行查询</small></header>
                  <div className="bi-card-body">
                    <div className="bi-row">
                      <span className="bi-label">连接</span>
                      <Select value={connectionId || undefined} onChange={setConnectionId}
                        options={connections.map((item) => ({ value: item.id, label: `${item.name} · ${item.engine}` }))}
                        style={{ width: 320 }} placeholder="选择连接" />
                      <WbToolButton className="bi-primary" icon={<Play size={14} />} loading={busy}
                        onClick={() => void runQuery()} label="执行查询" />
                    </div>
                    <Input.TextArea className="bi-sql" rows={4} value={sql} onChange={(event) => setSql(event.target.value)} spellCheck={false}
                      placeholder="SELECT category, SUM(value) AS total FROM t GROUP BY category" />
                  </div>
                </section>

                <section className="bi-card">
                  <header className="bi-card-head"><span>字段与图表</span><small>{columns.length} 列 · {rows.length} 行</small></header>
                  <div className="bi-card-body">
                    <div className="bi-row">
                      <span className="bi-label">X 轴</span>
                      <Select value={xField || undefined} onChange={setXField}
                        options={columns.map((item) => ({ value: item, label: item }))} style={{ width: 220 }} placeholder="分类字段" />
                      <span className="bi-label">Y 轴</span>
                      <Select mode="multiple" value={yFields} onChange={setYFields}
                        options={columns.map((item) => ({ value: item, label: item }))} style={{ flex: 1 }} placeholder="数值字段" />
                    </div>
                    <div className="bi-row">
                      <span className="bi-label">图表</span>
                      <Select value={chartType} onChange={setChartType} options={CHART_TYPES} style={{ width: 140 }} />
                      <span className="bi-label">聚合</span>
                      <Select value={aggregation} onChange={setAggregation}
                        options={[
                          { value: "none", label: "原始值" }, { value: "sum", label: "求和" },
                          { value: "count", label: "计数" }, { value: "avg", label: "平均" },
                        ]} style={{ width: 140 }} />
                    </div>
                  </div>
                </section>

                <section className="bi-card bi-preview">
                  <header className="bi-card-head"><span>预览</span><small>{chartData.labels.length} 个数据点</small></header>
                  <div className="bi-card-body">
                    {chartError && <Alert type="error" message={chartError} />}
                    {preview && <Alert type="info" message="设计预览省略了部分数据，保存后的仪表盘使用完整查询结果统计。" />}
                    <MiniChart type={chartType} data={chartData} height={280} />
                  </div>
                </section>

                <div className="bi-save-bar">
                  <Input value={title} onChange={(event) => setTitle(event.target.value)} placeholder="图表标题" />
                  <WbToolButton className="bi-primary" icon={<Save size={14} />} loading={busy}
                    onClick={() => void saveWidget()} label="保存到仪表盘" />
                </div>
              </div>
            ),
          },
          {
            key: "dashboard",
            label: "仪表盘",
            children: (
              <div className="bi-dashboard">
                <div className="bi-dashboard-bar">
                  <WbToolButton icon={<RefreshCw size={14} />} loading={refreshing}
                    onClick={() => void refreshDashboard()} label="刷新全部" />
                  <Text type="secondary">共 {widgets.length} 个图表</Text>
                </div>
                <div className="bi-dashboard-grid">
                  {widgets.map((widget) => (
                    <section className="bi-widget" key={widget.id}>
                      <header className="bi-widget-head">
                        <b>{widget.title}</b>
                        <Space size={4}>
                          <Text type="secondary">{widget.type}</Text>
                          <WbToolButton danger icon={<Trash2 size={13} />} ariaLabel="删除图表"
                            onClick={() => void removeWidget(widget.id)} />
                        </Space>
                      </header>
                      {dashboardErrors[widget.id]
                        ? <Alert type="error" message={dashboardErrors[widget.id]} />
                        : <MiniChart type={widget.type as ChartType} data={dashboardData[widget.id] ?? EMPTY_CHART} height={220} />}
                      <footer className="bi-widget-meta">{widget.xField} · {widget.yFields.join("、")}</footer>
                    </section>
                  ))}
                  {widgets.length === 0 && (
                    <div className="bi-chart-empty"><BarChart3 size={24} />
                      <span>还没有保存的图表，请先在「图表设计」中创建一个。</span></div>
                  )}
                </div>
              </div>
            ),
          },
        ]} />
      </div>
    </Drawer>
  );
}

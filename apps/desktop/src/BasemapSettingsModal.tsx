import { useEffect, useState } from "react";
import { Alert, Button, Input, InputNumber, Modal, Space, Switch, message } from "antd";
import { Map as MapIcon, Plus, Save, Trash2 } from "lucide-react";
import {
  BASEMAP_EXAMPLES,
  loadBasemaps,
  saveBasemaps,
  validateXyzUrlTemplate,
  type BasemapLayerConfig,
} from "./basemap-store";
import "./ai-settings.css";

interface BasemapSettingsModalProps {
  open: boolean;
  onClose: () => void;
}

function createDraft(example?: (typeof BASEMAP_EXAMPLES)[number]): BasemapLayerConfig {
  return {
    id: globalThis.crypto?.randomUUID?.() ?? `basemap-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`,
    name: example?.name ?? "自定义底图",
    urlTemplate: example?.urlTemplate ?? "https://tile.openstreetmap.org/{z}/{x}/{y}.png",
    subdomains: example?.subdomains ?? "",
    minZoom: example?.minZoom ?? 0,
    maxZoom: example?.maxZoom ?? 19,
    opacity: 1,
    enabled: true,
  };
}

export default function BasemapSettingsModal({ open, onClose }: BasemapSettingsModalProps) {
  const [items, setItems] = useState<BasemapLayerConfig[]>([]);

  useEffect(() => {
    if (!open) return;
    setItems(loadBasemaps());
  }, [open]);

  function updateItem(index: number, patch: Partial<BasemapLayerConfig>) {
    setItems((current) => current.map((item, idx) => (idx === index ? { ...item, ...patch } : item)));
  }

  function handleSave() {
    for (let index = 0; index < items.length; index += 1) {
      const item = items[index]!;
      if (!item.name.trim()) {
        message.warning(`第 ${index + 1} 个底图请填写名称。`);
        return;
      }
      const err = validateXyzUrlTemplate(item.urlTemplate);
      if (err) {
        message.warning(`底图「${item.name}」：${err}`);
        return;
      }
    }
    saveBasemaps(items);
    message.success(items.length > 0 ? `已保存 ${items.length} 个底图配置。` : "已清空底图配置，地图将仅显示几何要素。");
    onClose();
  }

  return (
    <Modal
      open={open}
      onCancel={onClose}
      width={780}
      destroyOnHidden
      className="wb-surface ai-settings-modal"
      title={<span className="ai-settings-title"><MapIcon size={16} />地图底图配置</span>}
      footer={
        <div className="ai-settings-footer">
          <Button onClick={onClose}>取消</Button>
          <Button type="primary" icon={<Save size={14} />} onClick={handleSave}>保存配置</Button>
        </div>
      }
    >
      <div className="ai-settings">
        <div className="ai-settings-scroll">
          <Alert
            showIcon
            type="info"
            className="ai-security-alert"
            message="支持 Web 墨卡托投影（EPSG:3857）Google XYZ 切片规则"
            description={
              <span>
                占位符支持 <code className="basemap-code">{"{z}"}</code> <code className="basemap-code">{"{x}"}</code>{" "}
                <code className="basemap-code">{"{y}"}</code> 及可选子域 <code className="basemap-code">{"{s}"}</code>
                ；配置后可在「空间结果预览」和「GIS 交换预览」中自由选择叠加，未配置时仅显示几何要素。
              </span>
            }
          />

          <section className="ai-setting-section">
            <div className="ai-setting-heading">
              <div>
                <b>已配置底图（{items.length}）</b>
                <span>支持配置多个底图，在地图工具栏随时切换或关闭叠加</span>
              </div>
              <Space size={6} wrap>
                <Button size="small" onClick={() => setItems((curr) => [...curr, createDraft(BASEMAP_EXAMPLES[0])])}>
                  添加 OSM 样例
                </Button>
                <Button size="small" icon={<Plus size={13} />} onClick={() => setItems((curr) => [...curr, createDraft()])}>
                  新增底图
                </Button>
              </Space>
            </div>

            {items.length === 0 ? (
              <div className="basemap-empty">
                <div>当前未配置任何底图（地图将仅显示几何要素）。</div>
                <Space size={8} wrap>
                  {BASEMAP_EXAMPLES.map((example) => (
                    <Button key={example.name} size="small" onClick={() => setItems([createDraft(example)])}>
                      使用样例：{example.name}
                    </Button>
                  ))}
                </Space>
              </div>
            ) : (
              items.map((item, index) => (
                <div className="ai-model-card" key={item.id}>
                  <div className="ai-model-card-top">
                    <span className="ai-model-badge">MAP {String(index + 1).padStart(2, "0")}</span>
                    <label className="ai-switch-label">
                      <Switch
                        size="small"
                        checked={item.enabled}
                        onChange={(enabled) => updateItem(index, { enabled })}
                      />
                      <span>{item.enabled ? "已启用" : "已停用"}</span>
                    </label>
                    <Button
                      size="small"
                      type="text"
                      danger
                      icon={<Trash2 size={14} />}
                      aria-label="删除底图"
                      onClick={() => setItems((curr) => curr.filter((_, idx) => idx !== index))}
                    />
                  </div>

                  <div className="ai-field-grid">
                    <label>
                      <span>底图名称</span>
                      <Input
                        value={item.name}
                        placeholder="例如：OpenStreetMap 标准底图"
                        onChange={(event) => updateItem(index, { name: event.target.value })}
                      />
                    </label>
                    <label>
                      <span>子域（可选，用于 {"{s}"}）</span>
                      <Input
                        value={item.subdomains ?? ""}
                        placeholder="例如：a,b,c（留空则不使用）"
                        onChange={(event) => updateItem(index, { subdomains: event.target.value })}
                      />
                    </label>
                    <label className="wide">
                      <span>XYZ 切片 URL 模板</span>
                      <Input
                        value={item.urlTemplate}
                        placeholder="https://tile.openstreetmap.org/{z}/{x}/{y}.png"
                        onChange={(event) => updateItem(index, { urlTemplate: event.target.value })}
                      />
                    </label>
                    <label>
                      <span>层级范围（最小 ~ 最大）</span>
                      <div className="basemap-zoom-range">
                        <InputNumber
                          min={0}
                          max={22}
                          value={item.minZoom ?? 0}
                          onChange={(value) => updateItem(index, { minZoom: Number(value ?? 0) })}
                        />
                        <span className="basemap-zoom-sep">~</span>
                        <InputNumber
                          min={0}
                          max={22}
                          value={item.maxZoom ?? 19}
                          onChange={(value) => updateItem(index, { maxZoom: Number(value ?? 19) })}
                        />
                      </div>
                    </label>
                    <label>
                      <span>不透明度（0.1 ~ 1.0）</span>
                      <InputNumber
                        min={0.1}
                        max={1}
                        step={0.1}
                        value={item.opacity ?? 1}
                        onChange={(value) => updateItem(index, { opacity: Number(value ?? 1) })}
                      />
                    </label>
                  </div>
                </div>
              ))
            )}
          </section>
        </div>
      </div>
    </Modal>
  );
}

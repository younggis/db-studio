import { useState } from "react";
import { Input, InputNumber, Modal, Select } from "antd";

import type { PgvectorSearchInput } from "@db-studio/shared";

export type VectorSearchInput = Omit<PgvectorSearchInput, "vector" | "dimensions"> & { text: string };

export function VectorSearch({ schema, table, fields, onSearch, collection }: {
  schema: string;
  table: string;
  fields: Array<{ name: string; dataType: string; comment?: string | null }>;
  collection?: boolean;
  onSearch: (input: VectorSearchInput) => void;
}) {
  const [open, setOpen] = useState(false);
  const [column, setColumn] = useState(fields[0].name);
  const [text, setText] = useState("");
  const [metric, setMetric] = useState<VectorSearchInput["metric"]>("cosine");
  const [topK, setTopK] = useState<number | null>(10);
  const valid = topK !== null && Number.isInteger(topK) && topK >= 1 && topK <= 100
    && text.trim().length > 0 && fields.some(field => field.name === column);
  return <>
    <button type="button" className="wb-tool-btn" onClick={() => setOpen(true)}>语义相似检索</button>
    <Modal title={"语义相似检索 · " + schema + "." + table} open={open}
      okText="检索" cancelText="取消" onCancel={() => setOpen(false)}
      okButtonProps={{ disabled: !valid }}
      onOk={() => {
        if (!valid || topK === null) return;
        setOpen(false);
        onSearch({ schema, table, column, metric, text: text.trim(), topK });
      }}>
      <div style={{ display: "grid", gap: 10 }}>
        <label>检索文本
          <Input.TextArea rows={3} maxLength={4000} value={text} onChange={event => setText(event.target.value)} />
        </label>
        <small>检索文本将发送至 AI 设置中配置的 Embedding 服务。请使用与入库时相同的模型。</small>
        <Select aria-label="向量列" value={column} onChange={setColumn}
          options={fields.map(field => ({ value: field.name, label: [field.name, field.dataType, collection && field.comment].filter(Boolean).join(" · ") }))} />
        {collection ? <small>使用集合向量索引的距离度量。</small> : <Select aria-label="距离度量" value={metric} onChange={setMetric} options={[
          { value: "cosine", label: "余弦距离 <=>" },
          { value: "l2", label: "欧氏距离 <->" },
          { value: "inner-product", label: "负内积 <#>" },
        ]} />}
        <label>Top-K（1–100） <InputNumber min={1} max={100} precision={0} value={topK} onChange={setTopK} /></label>
      </div>
    </Modal>
  </>;
}

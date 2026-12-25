// Pure Ant Design lazy data table wrapper (vendor-free).
import { Table } from "antd";
import type { TableProps } from "antd";

export default function LazyDataTable<RecordType extends object = any>(props: TableProps<RecordType>) {
  return <Table<RecordType> {...props} />;
}

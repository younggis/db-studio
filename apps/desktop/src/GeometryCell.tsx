import { MapPin, Route, Square } from "lucide-react";
import { isSpatialPreviewValue, type QueryResultColumn } from "@db-studio/shared";

interface GeometryCellProps {
  value: unknown;
  column?: QueryResultColumn;
  onOpenFullMap: () => void;
}

export default function GeometryCell({ value, column, onOpenFullMap }: GeometryCellProps) {
  if (value == null) return <span className="geometry-null">NULL</span>;
  if (typeof value === "string" && value.startsWith("〔")) return <span>{value}</span>;

  const preview = isSpatialPreviewValue(value) ? value : undefined;
  const geometryType = preview?.geometryType ?? column?.geometryType ?? "Geometry";
  const srid = preview?.srid ?? column?.srid;
  const coordinateDimension = column?.coordinateDimension;
  const Icon = geometryType.endsWith("Point") ? MapPin : geometryType.endsWith("LineString") ? Route : Square;
  const baseLabel = coordinateDimension && coordinateDimension > 2
    ? `${geometryType} (${coordinateDimension}D)`
    : geometryType;
  const label = preview?.sourceFormat === "wkt"
    ? preview.wktExcerpt
    : preview?.truncated
      ? `${baseLabel} (已抽样)`
      : baseLabel;

  // The map owns parsing and vertex budgets. Mounting a result row only
  // needs metadata, even when the geometry includes many coordinates.
  return (
    <button
      type="button"
      className="geometry-cell-button"
      title={srid == null ? "打开空间预览" : `打开空间预览 (SRID ${srid})`}
      onClick={onOpenFullMap}
    >
      <Icon size={14} />
      <span style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{label}</span>
    </button>
  );
}

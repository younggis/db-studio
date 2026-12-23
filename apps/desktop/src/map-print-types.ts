export type PrintJobSpecVersion = 1;
export type ExtentMode = "bbox" | "centerScale";
export type ExtentCrs = "EPSG:4326" | "EPSG:3857";
export type OutputFormat = "png" | "jpeg" | "geotiff" | "pdf";
export type GeoTiffCompression = "lzw" | "deflate" | "none";
export type ZoomMode = "auto" | "fixed";
export type StyleKind = "single" | "categorized" | "graduated";
export type GraduatedMethod = "equalInterval" | "quantile";
export type PointShape = "circle" | "square" | "diamond" | "triangle" | "star" | "cross";
export type LineCapStyle = "butt" | "round" | "square";
export type LineJoinStyle = "miter" | "round" | "bevel";
export type CornerPosition = "top-left" | "top-right" | "bottom-left" | "bottom-right";
export type ScaleBarPosition = "bottom-left" | "bottom-right";
export type NorthArrowPosition = "top-left" | "top-right";

export interface PrintExtentSpec {
  mode: ExtentMode;
  crs: ExtentCrs;
  minX?: number;
  minY?: number;
  maxX?: number;
  maxY?: number;
  centerLon?: number;
  centerLat?: number;
  scaleDenominator?: number;
}

export interface PrintPageSpec {
  widthMm: number;
  heightMm: number;
  dpi: number;
  marginMm: number;
}

export interface PrintOutputSpec {
  path: string;
  format: OutputFormat;
  jpegQuality: number;
  geotiffCompression: GeoTiffCompression;
  transparentBackground: boolean;
  backgroundColor: string;
}

export interface PrintBasemapSpec {
  enabled: boolean;
  urlTemplate: string;
  subdomains: string[];
  zoomMode: ZoomMode;
  fixedZoom: number | null;
  minZoom: number;
  maxZoom: number;
  opacity: number;
  headers: Record<string, string>;
  maxConcurrency: number;
  timeoutSec: number;
  retries: number;
  cacheDir: string | null;
}

export type PrintLayerSource =
  | {
      kind: "localFile";
      path: string;
      layerName?: string | null;
      sourceCrs?: string | null;
      encoding?: string | null;
      openOptions?: string[];
    }
  | {
      kind: "geojsonFile";
      path: string;
      sourceCrs?: string | null;
    }
  | {
      kind: "inlineGeojson";
      featureCollection: Record<string, unknown>;
      sourceCrs?: string | null;
    };

export type PrintSymbolSpec =
  | {
      type: "point";
      shape: PointShape;
      iconPath?: string | null;
      sizeMm: number;
      rotationDeg: number;
      color: string;
      strokeColor: string;
      strokeWidthMm: number;
    }
  | {
      type: "line";
      color: string;
      widthMm: number;
      dashArrayMm: number[];
      lineCap: LineCapStyle;
      lineJoin: LineJoinStyle;
    }
  | {
      type: "polygon";
      fillColor: string;
      fillOpacity: number;
      strokeColor: string;
      strokeWidthMm: number;
      dashArrayMm: number[];
    };

export interface PrintStyleRule {
  label: string;
  value?: string | number | boolean | null;
  min?: number | null;
  max?: number | null;
  inclusiveMax?: boolean;
  symbol: PrintSymbolSpec;
}

export interface PrintStyleSpec {
  kind: StyleKind;
  field?: string | null;
  classificationMethod?: GraduatedMethod | null;
  defaultSymbol: PrintSymbolSpec;
  rules: PrintStyleRule[];
}

export interface PrintLabelSpec {
  enabled: boolean;
  field: string;
  fontFamily?: string | null;
  fontSizePt: number;
  color: string;
  haloColor: string;
  haloWidthMm: number;
  offsetXMm: number;
  offsetYMm: number;
  allowOverlap: boolean;
}

export interface PrintLayerSpec {
  id: string;
  name: string;
  visible: boolean;
  opacity: number;
  source: PrintLayerSource;
  style: PrintStyleSpec;
  label: PrintLabelSpec;
}

export interface PrintLayoutSpec {
  showTitle: boolean;
  showLegend: boolean;
  legendPosition: CornerPosition;
  showScaleBar: boolean;
  scaleBarPosition: ScaleBarPosition;
  showNorthArrow: boolean;
  northArrowPosition: NorthArrowPosition;
  showBorder: boolean;
  showGraticule: boolean;
  // Fine-grained optional styling & placement (aligned with Rust shared spec)
  titleFontSizePt?: number;
  titleColor?: string;
  subtitleFontSizePt?: number;
  subtitleColor?: string;
  legendScale?: number;
  legendOffsetMm?: number;
  scaleBarScale?: number;
  scaleBarOffsetMm?: number;
  northArrowScale?: number;
  northArrowOffsetMm?: number;
}

export interface PrintJobSpec {
  version: PrintJobSpecVersion;
  title: string;
  subtitle: string;
  extent: PrintExtentSpec;
  page: PrintPageSpec;
  output: PrintOutputSpec;
  basemap: PrintBasemapSpec;
  layers: PrintLayerSpec[];
  layout: PrintLayoutSpec;
}

export interface PrintValidationIssue {
  code: string;
  severity: "error" | "warning";
  message: string;
  field?: string | null;
}

export interface PrintEstimateResult {
  valid: boolean;
  widthPx: number;
  heightPx: number;
  mapWidthPx: number;
  mapHeightPx: number;
  fittedBbox4326: [number, number, number, number];
  fittedExtent3857: [number, number, number, number];
  resolvedZoom: number | null;
  idealZoom: number | null;
  tilesX: number;
  tilesY: number;
  tilesTotal: number;
  estimatedPeakMemoryMiB: number;
  estimatedFileSizeMinBytes: number;
  estimatedFileSizeMaxBytes: number;
  availableDiskBytes: number | null;
  issues: PrintValidationIssue[];
}

export type PrintJobStatus =
  | "queued"
  | "validating"
  | "fetchingTiles"
  | "loadingLayers"
  | "rendering"
  | "finalizing"
  | "completed"
  | "failed"
  | "cancelled";

export interface PrintJobProgressEvent {
  jobId: string;
  status: PrintJobStatus;
  stage: string;
  progress: number;
  tilesDone: number;
  tilesTotal: number;
  failedTiles: number;
  bandsDone: number;
  bandsTotal: number;
  message: string;
  outputPath?: string | null;
  outputBytes?: number | null;
  durationMs?: number | null;
  skippedGeometries: number;
  warnings: string[];
  error?: string | null;
}

export interface LayerFieldSummary {
  name: string;
  isNumeric: boolean;
  geometryKind: "point" | "line" | "polygon" | "mixed" | string;
}

export interface PreviewSampleFeature {
  kind: "point" | "line" | "polygon";
  points: Array<[number, number]>;
  color?: string;
}

export interface MapPrintLaunchLayer {
  layer: PrintLayerSpec;
  isSessionTemp?: boolean;
  sampleFeatures?: PreviewSampleFeature[];
  bounds?: [number, number, number, number];
}

export interface MapPrintLaunchContext {
  sourceLabel?: string;
  title?: string;
  extent?: Partial<PrintExtentSpec>;
  basemap?: Partial<PrintBasemapSpec>;
  layers?: MapPrintLaunchLayer[];
  warnings?: string[];
}

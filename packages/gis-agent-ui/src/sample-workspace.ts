export interface SampleGeoJsonLayer {
  filename: string;
  label: string;
  content: string;
}

export interface SamplePromptPreset {
  title: string;
  prompt: string;
}

/**
 * Lightweight built-in spatial sample layers (Chengdu downtown roads + districts)
 * so first-time users can test GIS AI Agent in 1 click without preparing local files.
 */
export const SAMPLE_GIS_LAYERS: SampleGeoJsonLayer[] = [
  {
    filename: "sample_districts.geojson",
    label: "示例行政区（面）",
    content: JSON.stringify({
      type: "FeatureCollection",
      features: [
        {
          type: "Feature",
          properties: { district: "锦江区", zone: "核心区", pop_w: 90.3 },
          geometry: {
            type: "Polygon",
            coordinates: [[[104.065, 30.635], [104.105, 30.635], [104.105, 30.668], [104.065, 30.668], [104.065, 30.635]]],
          },
        },
        {
          type: "Feature",
          properties: { district: "青羊区", zone: "核心区", pop_w: 95.6 },
          geometry: {
            type: "Polygon",
            coordinates: [[[104.020, 30.655], [104.065, 30.655], [104.065, 30.692], [104.020, 30.692], [104.020, 30.655]]],
          },
        },
        {
          type: "Feature",
          properties: { district: "武侯区", zone: "南部片区", pop_w: 120.8 },
          geometry: {
            type: "Polygon",
            coordinates: [[[104.025, 30.612], [104.072, 30.612], [104.072, 30.655], [104.025, 30.655], [104.025, 30.612]]],
          },
        },
      ],
    }),
  },
  {
    filename: "sample_roads.geojson",
    label: "示例路网（线）",
    content: JSON.stringify({
      type: "FeatureCollection",
      features: [
        {
          type: "Feature",
          properties: { name: "人民南路", road_class: "主干道", lanes: 8 },
          geometry: {
            type: "LineString",
            coordinates: [[104.066, 30.682], [104.066, 30.658], [104.066, 30.620]],
          },
        },
        {
          type: "Feature",
          properties: { name: "蜀都大道", road_class: "主干道", lanes: 6 },
          geometry: {
            type: "LineString",
            coordinates: [[104.022, 30.662], [104.066, 30.660], [104.102, 30.655]],
          },
        },
        {
          type: "Feature",
          properties: { name: "一环路南段", road_class: "快速路", lanes: 6 },
          geometry: {
            type: "LineString",
            coordinates: [[104.028, 30.640], [104.066, 30.638], [104.098, 30.642]],
          },
        },
        {
          type: "Feature",
          properties: { name: "锦里支路", road_class: "支路", lanes: 2 },
          geometry: {
            type: "LineString",
            coordinates: [[104.045, 30.646], [104.058, 30.646], [104.064, 30.642]],
          },
        },
      ],
    }),
  },
];

export const SAMPLE_GIS_PROMPTS: SamplePromptPreset[] = [
  {
    title: "裁剪 + 道路长度统计",
    prompt: "用行政区(L1)裁剪路网(L2)，按行政区统计道路总长度（公里），并导出裁剪结果为 GeoPackage。",
  },
  {
    title: "500 米道路缓冲区",
    prompt: "筛选 L2 中的主干道并生成 500 米缓冲区，计算缓冲区总面积（平方公里）。",
  },
  {
    title: "几何质检 + 面积统计",
    prompt: "检查 L1 和 L2 的几何合法性，计算 L1 每个行政区的面积（平方公里）并输出汇总结果。",
  },
];

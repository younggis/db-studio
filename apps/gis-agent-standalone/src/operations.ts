export const overlays = {
  gis_clip: "裁剪",
  gis_intersect: "相交",
  gis_difference: "差集",
  gis_spatial_join: "空间连接（首个相交）",
} as const;
export const paired = (tool: string) => Object.prototype.hasOwnProperty.call(overlays, tool);
export const toolNames = {
  ...overlays,
  gis_buffer: "缓冲区",
  gis_calc_geometry: "几何指标",
  gis_fix_geometry: "修复几何",
  gis_centroid: "质心",
  gis_convex_hull: "凸包",
  gis_multipart_to_singlepart: "多部件拆分",
  gis_reproject: "重投影",
} as const;

export const projections = ["EPSG:4326", "EPSG:3857"] as const;

export type Operation = { tool: keyof typeof toolNames; meters?: number; targetCrs?: typeof projections[number] };

// Only transfer operation parameters. Runtime handles, paths and approvals stay local.
export function copyOperations(steps: Operation[]): Operation[] {
  return steps.map(({ tool, meters, targetCrs }) => ({ tool, meters, targetCrs }));
}

export function makeTemplate(operations: Operation[], id: string) {
  const steps = operations.map(({ tool, meters, targetCrs }, i) => {
    const sourceHandle = i ? "T" + i : "L1";
    return { title: toolNames[tool], toolName: tool, risk: "L2", inputHandles: paired(tool) ? [sourceHandle, "L2"] : [sourceHandle],
      outputHandle: "T" + (i + 1), args: { ...(paired(tool) ? { overlayVersion: 1, maskHandle: "L2" } : {}), sourceHandle, distanceMeters: meters, targetCrs } };
  });
  return { id, name: "Web", createdAt: new Date().toISOString(), steps };
}

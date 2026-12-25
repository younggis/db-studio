import { loadGisNativeAddon, resolveGisEngineMode } from "./native.js";
import { DEFAULT_SNAP_CONFIG, SnapIndex, mapToPixel, pixelToMap, solveGeoreference, validateEditGeometry, } from "./edit-kernel.js";
export function snapPointWithNativeFallback(input, env = process.env) {
    const scale = input.scale ?? 1;
    const rawConfig = input.config ?? DEFAULT_SNAP_CONFIG;
    const config = {
        ...rawConfig,
        tolerancePx: Number.isFinite(rawConfig.tolerancePx) ? rawConfig.tolerancePx : DEFAULT_SNAP_CONFIG.tolerancePx,
    };
    if (!Number.isFinite(input.cursor[0])
        || !Number.isFinite(input.cursor[1])
        || !Number.isFinite(scale)
        || scale <= 0) {
        return {
            snapped: false,
            kind: null,
            point: [input.cursor[0], input.cursor[1]],
            distanceWorld: 0,
            distancePx: 0,
            layerIndex: null,
            featureIndex: null,
            partIndex: null,
            vertexIndex: null,
        };
    }
    if (resolveGisEngineMode(env) !== "cli") {
        const addon = loadGisNativeAddon(env);
        if (addon?.snapPointJson) {
            return JSON.parse(addon.snapPointJson(JSON.stringify({
                cursor: input.cursor,
                scale,
                config,
                geometries: input.geometries,
                excludeVertex: input.excludeVertex ?? null,
            })));
        }
    }
    const index = SnapIndex.fromGeometries(input.geometries);
    return index.snap(input.cursor, scale, config, input.excludeVertex);
}
export function solveGeorefWithNativeFallback(gcps, mode = "affine", imageWidth, imageHeight, env = process.env) {
    const activeGcps = [];
    for (const g of gcps) {
        if (!g.enabled)
            continue;
        if (![g.pixelX, g.pixelY, g.mapX, g.mapY].every(Number.isFinite)) {
            throw new Error(`控制点 ${g.id} 包含无效坐标`);
        }
        activeGcps.push(g);
    }
    if (resolveGisEngineMode(env) !== "cli") {
        const addon = loadGisNativeAddon(env);
        if (addon?.solveGeorefJson) {
            return JSON.parse(addon.solveGeorefJson(JSON.stringify({
                gcps: activeGcps,
                mode,
                imageWidth: imageWidth !== undefined && Number.isFinite(imageWidth) ? imageWidth : null,
                imageHeight: imageHeight !== undefined && Number.isFinite(imageHeight) ? imageHeight : null,
            })));
        }
    }
    return solveGeoreference(activeGcps, mode, imageWidth, imageHeight);
}
export function applyGeorefPointWithNativeFallback(solution, direction, x, y, env = process.env) {
    if (!Number.isFinite(x) || !Number.isFinite(y)) {
        throw new Error(direction === "pixelToMap" ? "像素坐标必须为有限数值" : "地理坐标必须为有限数值");
    }
    if (solution.mode === "affine" && !solution.affine) {
        throw new Error("Missing affine coefficients in GeorefSolution");
    }
    if (solution.mode === "polynomial2" && !solution.poly2) {
        throw new Error("Missing poly2 coefficients in GeorefSolution");
    }
    if (resolveGisEngineMode(env) !== "cli") {
        const addon = loadGisNativeAddon(env);
        if (addon?.applyGeorefPointJson) {
            const res = JSON.parse(addon.applyGeorefPointJson(JSON.stringify({
                solution,
                direction,
                x,
                y,
            })));
            return [res.x, res.y];
        }
    }
    return direction === "pixelToMap" ? pixelToMap(solution, x, y) : mapToPixel(solution, x, y);
}
export function validateEditGeometryWithNativeFallback(input, env = process.env) {
    if (resolveGisEngineMode(env) !== "cli") {
        const addon = loadGisNativeAddon(env);
        if (addon?.validateEditGeometryJson) {
            return JSON.parse(addon.validateEditGeometryJson(JSON.stringify({
                geometry: input.geometry,
                expectedType: input.expectedType ?? null,
                useGeos: input.useGeos ?? true,
                makeValid: input.makeValid ?? false,
                gdalBin: input.gdalBin ?? null,
            })));
        }
    }
    return validateEditGeometry(input.geometry, input.expectedType);
}
//# sourceMappingURL=edit-kernel-native.js.map
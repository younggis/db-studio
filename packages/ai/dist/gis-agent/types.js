export function publicHandle(handle) {
    return {
        handleId: handle.handleId,
        kind: handle.kind,
        displayName: handle.displayName,
        ...(handle.layerName ? { layerName: handle.layerName } : {}),
        ...(handle.connectionId ? { connectionId: handle.connectionId } : {}),
        ...(handle.schema ? { schema: handle.schema } : {}),
        ...(handle.tableName ? { tableName: handle.tableName } : {}),
        metadata: {
            ...handle.metadata,
            ...(handle.metadata.raster ? {
                raster: {
                    ...handle.metadata.raster,
                    bands: handle.metadata.raster.bands.map((band) => ({ ...band })),
                    ...(handle.metadata.raster.pixelSize ? { pixelSize: [...handle.metadata.raster.pixelSize] } : {}),
                },
            } : {}),
            fields: handle.metadata.fields.map((field) => ({ ...field })),
        },
    };
}
//# sourceMappingURL=types.js.map
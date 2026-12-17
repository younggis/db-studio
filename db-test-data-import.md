# 测试数据库与导入表清单

日期：2026-12-15

样例数据（统一转为 WGS84 GeoJSON 后导入）：

| 类型 | 源文件 | 要素数 |
|---|---|---:|
| 点 | `F:\GeoData\Export_Output_5.shp` | 820 |
| 线 | `F:\GeoData\road_line.shp` | 3752 |
| 面 | `F:\GeoData\road_buffer.shp` | 3752 |

## 1. 数据库 → 表的关系

### PostGIS（推荐的空间库）
- 地址：`127.0.0.1:25432`，容器 `db-studio-postgis-test`
- 连接：`postgresql://dbstudio:rGuSw2xLMcJOsdnFw96kMr+ZoPCAT6KuHbcGI38fpss=@127.0.0.1:25432/dbstudio_test`（`DBSTUDIO_PG_PASSWORD`）

| 表 | 行数 | 空间字段 | 类型 / SRID |
|---|---:|---|---|
| `public.sample_points` | 820 | `geom` | POINT / 4326 |
| `public.sample_lines` | 3752 | `geom` | LINESTRING / 4326 |
| `public.sample_polygons` | 3752 | `geom` | POLYGON / 4326 |

### PostgreSQL（无 PostGIS，回退用途）
- 地址：`127.0.0.1:25433`，容器 `db-studio-postgres-test`
- 连接：`postgresql://dbstudio:rGuSw2xLMcJOsdnFw96kMr+ZoPCAT6KuHbcGI38fpss=@127.0.0.1:25433/dbstudio_test`（`DBSTUDIO_PG_PASSWORD`）

| 表 | 行数 | 几何列 | 说明 |
|---|---:|---|---|
| `public.sample_points` | 820 | `geometry`（文本） | 存 GeoJSON 文本，无空间类型 |
| `public.sample_lines` | 3752 | `geometry`（文本） | 同上 |
| `public.sample_polygons` | 3752 | `geometry`（文本） | 同上 |

### MySQL
- 地址：`127.0.0.1:23306`，容器 `db-studio-mysql-test`
- 连接：`mysql://dbstudio:ZVMiX2BYqb7HedBrE5gMj5iT5qMgGwbfWpjNehGb_jo@127.0.0.1:23306/dbstudio_test`（root 密码 `MaJILGB3otrUSxii10htc13BJ3MMmyrOOWS94IZoMYI`）

| 表 | 行数 | 空间字段 | 类型 / SRID |
|---|---:|---|---|
| `dbstudio_test.sample_points` | 820 | `geom` | 4326 |
| `dbstudio_test.sample_lines` | 3752 | `geom` | 4326 |
| `dbstudio_test.sample_polygons` | 3752 | `geom` | 4326 |

### MariaDB
- 地址：`127.0.0.1:23307`，容器 `db-studio-mariadb-test`
- 连接：`mysql://dbstudio:i1QS6HlWkLcPIiF2RYJOoYVT9W9ndWiAsiGJ7kW5gog@127.0.0.1:23307/dbstudio_test`（root 密码 `bX3JVU9POn3PQac-rphq2cDRNTkqEm9eQwexz9UXmVM`）

| 表 | 行数 | 空间字段 | 类型 / SRID |
|---|---:|---|---|
| `dbstudio_test.sample_points` | 820 | `geom` | 4326 |
| `dbstudio_test.sample_lines` | 3752 | `geom` | 4326 |
| `dbstudio_test.sample_polygons` | 3752 | `geom` | 4326 |

### SQL Server
- 地址：`127.0.0.1:21433`，容器 `db-studio-sqlserver-test`
- 连接：`Server=127.0.0.1,21433;Database=dbstudio_test;User Id=sa;Password=Aa9!8B6BA8ED0FB88EECC43FFB1C335D90D82DE805D09215269A08D3042A;TrustServerCertificate=true`（`SQLSERVER_SA_PASSWORD`）

| 表 | 行数 | 空间字段 | 类型 / SRID |
|---|---:|---|---|
| `dbo.sample_points` | 820 | `geom` | geometry / 4326 |
| `dbo.sample_lines` | 3752 | `geom` | geometry / 4326 |
| `dbo.sample_polygons` | 3752 | `geom` | geometry / 4326 |

### Oracle
- 地址：`127.0.0.1:21521`，容器 `db-studio-oracle-test`
- 连接：`SYSTEM/ggDbMiUrP2X#ehJR5zqj7wWcg8UyHXyV@//127.0.0.1:21521/FREEPDB1`（`ORACLE_PASSWORD`）

| 表 | 行数 | 空间字段 | 类型 |
|---|---:|---|---|
| `SYSTEM.SAMPLE_POINTS` | 820 | `geom` | SDO_GEOMETRY |
| `SYSTEM.SAMPLE_LINES` | 3752 | `geom` | SDO_GEOMETRY |
| `SYSTEM.SAMPLE_POLYGONS` | 3752 | `geom` | SDO_GEOMETRY |

### MongoDB
- 地址：`127.0.0.1:27018`，容器 `db-studio-mongodb-test`
- 连接：`mongodb://dbstudio:paf_wZnAROdiLjlDZeKmYXkfDQKBBB0ROTJKeLMTxjI@127.0.0.1:27018/dbstudio_test?authSource=admin`（`MONGODB_ROOT_PASSWORD`）

| 集合 | 文档数 | 几何字段 | 说明 |
|---|---:|---|---|
| `dbstudio_test.sample_points` | 820 | `geometry` | GeoJSON 文档 |
| `dbstudio_test.sample_lines` | 3752 | `geometry` | GeoJSON 文档 |
| `dbstudio_test.sample_polygons` | 3752 | `geometry` | GeoJSON 文档 |

## 2. 图层 × 数据库 矩阵

| 图层 | PostGIS | PostgreSQL | MySQL | MariaDB | SQL Server | Oracle | MongoDB |
|---|---:|---:|---:|---:|---:|---:|---:|
| 点 `sample_points` | 820 | 820 | 820 | 820 | 820 | 820 | 820 |
| 线 `sample_lines` | 3752 | 3752 | 3752 | 3752 | 3752 | 3752 | 3752 |
| 面 `sample_polygons` | 3752 | 3752 | 3752 | 3752 | 3752 | 3752 | 3752 |

## 3. 备注

- PostGIS（25432）是唯一带完整空间能力的 PostgreSQL 目标；25433 的普通 PostgreSQL 容器没有 PostGIS，几何只能以 GeoJSON 文本保存。
- Oracle GIS 导入在单个几何 WKT 超过约 4000 字节时会报 `ORA-01461`；本次面数据因此选用 `road_buffer.shp`（最大 WKT 866 字符）。
- Oracle 中另有中间尝试遗留的表 `SAMPLE_sample_points`、`SAMPLE_sample_lines`，CLI 对带引号的混合大小写标识符按大写解析，无法直接 DROP，可手工清理。
- 导入均使用产品自身的 CLI：`gis import`（PostGIS/MySQL/MariaDB/SQL Server/Oracle）、`mongo geo-import`（MongoDB）、`data import`（普通 PostgreSQL）。

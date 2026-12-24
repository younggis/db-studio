# Spatial Eval Harness（#9 离线空间评测与回归台架）

本目录实现 `docs/spatial-harness-architecture-and-spec.md` 中定义的 **确定性空间评测门禁**，覆盖 7 大评测维度（共 10 个核心门禁基准用例）：

- `EVAL-01 / 02`：CRS 4326 米级操作拦截与跨图层 SRID 冲突预检
- `EVAL-03`：不相交 BBox 裁剪前阻断空算
- `EVAL-04 / 05`：Post-flight 0 要素异常捕获与 100x 连接膨胀预警
- `EVAL-06`：Tier 2 无外部数据库嵌入式 SQL 路由与 DDL/注入阻断
- `EVAL-07`：Tier 3 沙箱微算子分段衰减打分与几何细长度惩罚
- `EVAL-08`：多轮 `Paused-on-Error` 失败现场快照与前序句柄保留
- `EVAL-09`：血缘回溯剪枝失败分支编译干净 GP 路径
- `EVAL-10`：`#6` 自动分级设色与 300 DPI `PrintJobSpec` 生成验证

## 运行方式

```bash
pnpm vitest run tests/spatial-harness-eval/runner.test.ts
```

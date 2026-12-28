# DB Studio 文档索引

本目录汇总 DB Studio 与可插拔 GIS AI 助手的架构设计、打包发布指南与运维文档。

| 文档 | 说明 |
| :--- | :--- |
| [产品迭代路线与实施方案](product-iteration-roadmap.md) | 从工作台提效到空间数据治理与自动化的四阶段交付范围、双端分工及验收标准 |
| [打包与发布指南](packaging-guide.md) | 测试包、现代版部署包、Windows Server 2012 R2 兼容包、独立 GIS AI 助手部署包与 Docker 镜像的一键打包说明 |
| [双版本（Web / Rust）长期维护规范](dual-edition-maintenance.md) | `web` 版（Rust + React / Tauri）与 `rust` 版（纯 Rust GPU 原生版）的目录映射、分支策略、差异化限制与迭代检查清单 |
| [GIS AI Agent 架构与设计](gis-ai-agent-design.md) | 受控空间分析引擎、作用域安全模型（`ScopeGuard`）、可插拔架构（`@db-studio/gis-agent-ui`）与多空间库读写设计 |
| [Spatial Harness 通用任务与空间工具扩展实施方案](superpowers/plans/2026-12-27-spatial-harness-runtime.md) | 基于现有 63 个 GIS 工具的 V2 设计提案，含双端接入、资源与审批协议、首批 30 项能力、开发任务及验收矩阵 |
| [独立 GIS AI 助手使用与部署](../apps/gis-agent-standalone/README.md) | 独立 Web + HTTP/SSE 服务端启动、PostGIS 连接管理、HTTP API 与 Docker Compose 部署指南 |
| [GIS Agent 核心包说明](../packages/gis-agent/README.md) | 宿主无关内核 `GisAgentPlugin`、`LocalGisMcpServer` 与第三方宿主嵌入说明 |
| [产品优化规划设计文档](optimization-roadmap.md) | DB Studio 演进规划、工作台交互与核心功能设计记录 |
| [测试数据导入说明](test-data-import.md) | 本地多数据库与空间测试数据的初始化与导入步骤 |
| [本地数据库测试容器说明](../docker/README.md) | 开发与集成测试用的 Docker Compose 数据库环境配置 |

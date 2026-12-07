# 发布形态策略（2026-11-25，Tauri 迁移后更新）

> 原策略以 Electron + electron-builder 产物为对象，已随 Electron 移除而失效。
> 现行打包与产物说明见 [Tauri 双通道构建](tauri-dual-target.md)。

## 发布形态：两个通道，各出安装包与免安装包

| | 标准版 | 兼容版 |
| --- | --- | --- |
| 目标系统 | Windows 10/11、Server 2016+ | Windows Server 2012 R2 x64 |
| 命令 | `pnpm run package:modern` | `pnpm run package:legacy` |
| 产物 | `release-tauri/modern/` | `release-tauri/legacy/` |
| 安装包 | NSIS `.exe` + `.msi` | NSIS `.exe` + `.msi` |
| 免安装 | `DB-Studio-<版本>-modern-x64-portable.zip` | `DB-Studio-<版本>-legacy-x64-portable.zip` |
| 运行时 | 目标机已装 WebView2 | 随包 WebView2 109 + Node 18 |

每条 `package:*` 命令只构建该通道，输出目录内附 `manifest.json`（文件名、
字节数、SHA-256），发布说明与 README 只引用该清单里的文件。

## 仍未关闭的外部条件

- **GDAL 裁剪与许可证审计**：随包 GDAL/PROJ/GEOS 的传递依赖清单、NOTICE 与
  源码提供义务仍需逐项结论，外部分发前完成。
- **代码签名**：尚未配置证书，安装包未签名。
- **干净系统验收**：标准版与兼容版都需在全新 Windows VM/沙箱上完成
  安装、升级、卸载与 GUI 交互验收；兼容版还须在真实 2012 R2 镜像上验证
  随包 WebView2 109 与 Node 18。

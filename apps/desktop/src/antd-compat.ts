// Re-exports Ant Design while replacing Select and AutoComplete with portal-free,
// animation-free implementations so dropdowns open reliably on Windows Server
// 2012 R2 (WebView2 109 with software compositing).
export * from "antd/es/index.js";
export { SafeSelect as Select, SafeAutoComplete as AutoComplete } from "./SafeSelect";

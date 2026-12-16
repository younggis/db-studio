// Detects legacy / software-rasterized environments (Windows Server 2012 R2,
// WebView2 108/109) and enables the `legacy-lite` body class so CSS disables
// expensive shadows, backdrop blurs, and non-essential transitions.
const LEGACY_LITE_KEY = "db-studio:legacy-lite";

export function isLegacyLiteEnvironment(
  userAgent: string = typeof navigator !== "undefined" ? navigator.userAgent : "",
  override?: string | null,
): boolean {
  if (override === "1" || override === "true") return true;
  if (override === "0" || override === "false") return false;
  // Windows Server 2012 R2 / 8.1 (NT 6.3), 2012 / 8 (NT 6.2), 7 / 2008 R2 (NT 6.1)
  if (/Windows NT 6\.[123]\b/i.test(userAgent)) return true;
  // Fixed WebView2 109 or Chromium 108 legacy bundles
  const match = userAgent.match(/(?:Chrome|Edg)\/(\d+)\./i);
  if (match && Number(match[1]) <= 109) return true;
  return false;
}

export function applyLegacyLiteClass(): boolean {
  if (typeof document === "undefined" || !document.body) return false;
  let override: string | null = null;
  try {
    override = window.localStorage.getItem(LEGACY_LITE_KEY);
  } catch {
    override = null;
  }
  const enabled = isLegacyLiteEnvironment(navigator.userAgent, override);
  document.body.classList.toggle("legacy-lite", enabled);
  return enabled;
}

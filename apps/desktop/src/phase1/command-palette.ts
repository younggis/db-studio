// A1: Global Command Palette — registry, fuzzy + Pinyin-initial matching, MRU ranking.
// Keeps Ctrl+P for object search; default shortcut is Ctrl+K / Ctrl+Shift+P (configurable).

export type CommandCategory =
  | "connection"
  | "object"
  | "history"
  | "gis"
  | "remote"
  | "tool"
  | "action";

export interface CommandItem {
  id: string;
  title: string;
  subtitle?: string;
  category: CommandCategory;
  keywords?: string[];
  shortcut?: string;
  /** Whether this command requires an active database connection. */
  requiresConnection?: boolean;
  /** Explicit reason why the command is currently unavailable (e.g. missing permission or connection). */
  disabledReason?: string;
  /** Whether this command is dangerous and retains its original confirmation dialog. */
  dangerous?: boolean;
  execute: () => void | Promise<void>;
}

export interface CommandPaletteConfig {
  shortcut: string; // e.g. "Ctrl+K" or "Ctrl+Shift+P"
}

export interface RankedCommand {
  item: CommandItem;
  score: number;
  matchedIndices: number[];
  recentRank: number;
}

const MRU_STORAGE_KEY = "db-studio:command-palette:mru:v1";
const CONFIG_STORAGE_KEY = "db-studio:command-palette:config:v1";
const MAX_MRU = 50;

// Common Chinese character -> Pinyin initial map for workbench & GIS/DB domain terms.
const PINYIN_INITIAL_MAP: Record<string, string> = {
  查: "c", 询: "x", 表: "b", 视: "s", 图: "t", 函: "h", 数: "s", 据: "j", 库: "k",
  连: "l", 接: "j", 导: "d", 入: "r", 出: "c", 转: "z", 换: "h", 迁: "q", 移: "y",
  备: "b", 份: "f", 恢: "h", 复: "f", 同: "t", 步: "b", 结: "j", 构: "g", 设: "s",
  计: "j", 器: "q", 自: "z", 动: "d", 化: "h", 调: "d", 度: "d", 审: "s", 隐: "y",
  诊: "z", 断: "d", 空: "k", 间: "j", 索: "s", 引: "y", 层: "c", 体: "t", 检: "j",
  预: "y", 览: "l", 远: "y", 程: "c", 终: "z", 端: "d", 网: "w", 络: "l", 权: "q",
  限: "x", 事: "s", 务: "w", 会: "h", 话: "h", 执: "z", 行: "x", 划: "h", 片: "p",
  段: "d", 模: "m", 型: "x", 地: "d", 配: "p", 置: "z", 高: "g", 清: "q", 主: "z",
  题: "t", 切: "q", 新: "x", 建: "j", 打: "d", 开: "k", 保: "b", 存: "c", 格: "g",
  式: "s", 历: "l", 史: "s", 收: "s", 藏: "c", 任: "r", 中: "z", 心: "x", 对: "d",
  比: "b", 快: "k", 照: "z", 画: "h", 像: "x", 参: "c", 文: "w", 件: "j", 质: "z",
  修: "x", 监: "j", 控: "k", 团: "t", 队: "d", 工: "g", 作: "z", 流: "l", 命: "m",
  令: "l", 面: "m", 板: "b", 标: "b", 签: "q", 关: "g", 闭: "b", 助: "z", 手: "s",
  删: "s", 除: "c", 刷: "s", 路: "l", 城: "c", 市: "s", 河: "h", 铁: "t", 点: "d",
  线: "x", 边: "b", 界: "j", 统: "t", 分: "f", 析: "x", 固: "g", 定: "d", 筛: "s",
  选: "x", 编: "b", 辑: "j", 窗: "c", 口: "k", 项: "x", 目: "m", 管: "g", 理: "l",
  用: "y", 户: "h", 角: "j", 色: "s", 密: "m", 码: "m", 错: "c", 误: "w", 日: "r",
  志: "z", 慢: "m", 锁: "s", 等: "d", 待: "d", 阻: "z", 塞: "s", 链: "l",
  逻: "l", 与: "y", 实: "s", 系: "x", 批: "p", 量: "l", 择: "z",
  框: "k", 测: "c", 距: "j", 试: "s", 制: "z", 粘: "z", 贴: "t", 撤: "c", 销: "x",
  重: "c", 跑: "p", 概: "g", 航: "h", 脱: "t", 敏: "m", 详: "x", 情: "q", 跨: "k",
  源: "y", 拼: "p", 音: "y", 搜: "s", 屏: "p", 享: "x",
};

export function toPinyinInitials(text: string): string {
  let out = "";
  for (const ch of text) {
    const mapped = PINYIN_INITIAL_MAP[ch];
    if (mapped) {
      out += mapped;
    } else if (/[a-zA-Z0-9_]/.test(ch)) {
      out += ch.toLowerCase();
    }
  }
  return out;
}

export function loadCommandMru(): string[] {
  try {
    const raw = localStorage.getItem(MRU_STORAGE_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? parsed.filter((x): x is string => typeof x === "string") : [];
  } catch {
    return [];
  }
}

export function recordCommandUse(commandId: string): string[] {
  const prev = loadCommandMru().filter((id) => id !== commandId);
  const next = [commandId, ...prev].slice(0, MAX_MRU);
  try {
    localStorage.setItem(MRU_STORAGE_KEY, JSON.stringify(next));
  } catch {
    // ignore storage quota errors
  }
  return next;
}

export function loadCommandPaletteConfig(): CommandPaletteConfig {
  try {
    const raw = localStorage.getItem(CONFIG_STORAGE_KEY);
    if (!raw) return { shortcut: "Ctrl+K" };
    const parsed = JSON.parse(raw) as Partial<CommandPaletteConfig>;
    return {
      shortcut: typeof parsed.shortcut === "string" && parsed.shortcut.trim() ? parsed.shortcut.trim() : "Ctrl+K",
    };
  } catch {
    return { shortcut: "Ctrl+K" };
  }
}

export function saveCommandPaletteConfig(config: CommandPaletteConfig): void {
  try {
    localStorage.setItem(CONFIG_STORAGE_KEY, JSON.stringify(config));
  } catch {
    // ignore storage quota errors
  }
}

export function matchesConfiguredShortcut(event: KeyboardEvent, shortcut: string): boolean {
  const parts = shortcut.toLowerCase().split("+").map((p) => p.trim()).filter(Boolean);
  if (parts.length === 0) return false;
  const key = parts[parts.length - 1]!;
  const wantCtrl = parts.includes("ctrl") || parts.includes("cmd") || parts.includes("meta");
  const wantShift = parts.includes("shift");
  const wantAlt = parts.includes("alt");
  const hasCtrl = event.ctrlKey || event.metaKey;
  if (hasCtrl !== wantCtrl) return false;
  if (event.shiftKey !== wantShift) return false;
  if (event.altKey !== wantAlt) return false;
  return event.key.toLowerCase() === key;
}

function fuzzyScore(query: string, target: string): { score: number; indices: number[] } | null {
  const q = query.toLowerCase();
  const t = target.toLowerCase();
  if (!q) return { score: 0, indices: [] };

  // Exact substring bonus
  const exactIdx = t.indexOf(q);
  if (exactIdx >= 0) {
    const indices: number[] = [];
    for (let i = 0; i < q.length; i++) indices.push(exactIdx + i);
    const startBonus = exactIdx === 0 ? 45 : (exactIdx > 0 && /[\s._:/-]/.test(t[exactIdx - 1]!) ? 30 : 15);
    return { score: 80 + startBonus - exactIdx * 0.25, indices };
  }

  // Subsequence fuzzy match
  let qi = 0;
  let score = 0;
  let consecutive = 0;
  const indices: number[] = [];
  for (let ti = 0; ti < t.length && qi < q.length; ti++) {
    if (t[ti] === q[qi]) {
      indices.push(ti);
      consecutive += 1;
      score += 10 + consecutive * 4;
      if (ti === 0 || /[\s._:/-]/.test(t[ti - 1]!)) score += 12;
      qi += 1;
    } else {
      consecutive = 0;
    }
  }
  if (qi < q.length) return null;
  return { score: Math.max(1, score - (t.length - q.length) * 0.1), indices };
}

export function filterAndRankCommands(
  commands: CommandItem[],
  query: string,
  mruList: string[] = loadCommandMru(),
): RankedCommand[] {
  const trimmed = query.trim();
  const mruIndex = new Map<string, number>();
  mruList.forEach((id, idx) => mruIndex.set(id, idx));

  const results: RankedCommand[] = [];

  for (const item of commands) {
    const recentRank = mruIndex.has(item.id) ? mruIndex.get(item.id)! : -1;
    const mruBonus = recentRank >= 0 ? Math.max(5, 40 - recentRank * 2) : 0;

    if (!trimmed) {
      results.push({
        item,
        score: mruBonus,
        matchedIndices: [],
        recentRank,
      });
      continue;
    }

    let bestScore = -1;
    let bestIndices: number[] = [];

    const titleMatch = fuzzyScore(trimmed, item.title);
    if (titleMatch && titleMatch.score > bestScore) {
      bestScore = titleMatch.score + 20;
      bestIndices = titleMatch.indices;
    }

    const pinyinTitle = toPinyinInitials(item.title);
    if (pinyinTitle) {
      const pinyinMatch = fuzzyScore(trimmed, pinyinTitle);
      if (pinyinMatch && pinyinMatch.score + 10 > bestScore) {
        bestScore = pinyinMatch.score + 10;
        bestIndices = [];
      }
    }

    if (item.subtitle) {
      const subMatch = fuzzyScore(trimmed, item.subtitle);
      if (subMatch && subMatch.score > bestScore) {
        bestScore = subMatch.score;
        bestIndices = [];
      }
    }

    if (item.keywords) {
      for (const kw of item.keywords) {
        const kwMatch = fuzzyScore(trimmed, kw);
        if (kwMatch && kwMatch.score > bestScore) {
          bestScore = kwMatch.score;
          bestIndices = [];
        }
        const kwPinyin = toPinyinInitials(kw);
        if (kwPinyin) {
          const kwPyMatch = fuzzyScore(trimmed, kwPinyin);
          if (kwPyMatch && kwPyMatch.score > bestScore) {
            bestScore = kwPyMatch.score;
            bestIndices = [];
          }
        }
      }
    }

    if (bestScore >= 0) {
      results.push({
        item,
        score: bestScore + mruBonus,
        matchedIndices: bestIndices,
        recentRank,
      });
    }
  }

  results.sort((a, b) => {
    // Available commands slightly prioritized over disabled ones on tie
    const aDisabled = a.item.disabledReason ? 1 : 0;
    const bDisabled = b.item.disabledReason ? 1 : 0;
    if (b.score !== a.score) return b.score - a.score;
    if (aDisabled !== bDisabled) return aDisabled - bDisabled;
    return a.item.title.localeCompare(b.item.title, "zh-CN");
  });

  return results;
}

export const COMMAND_CATEGORY_LABELS: Record<CommandCategory, string> = {
  connection: "连接",
  object: "数据库对象",
  history: "历史与收藏",
  gis: "GIS 交换",
  remote: "远程运维",
  tool: "工作台工具",
  action: "快捷操作",
};

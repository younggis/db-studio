/**
 * 5-field local-time cron scheduler utilities aligned with
 * `crates/app-native/src/automation_runtime.rs`.
 */
function parseIntervalMinutes(scheduleCron) {
    const t = scheduleCron.trim();
    if (t.startsWith("*/")) {
        const num = Number.parseInt(t.slice(2).split(/\s+/)[0] ?? "", 10);
        if (Number.isFinite(num))
            return Math.min(Math.max(num, 1), 1440);
    }
    if (t.startsWith("every ")) {
        const num = Number.parseInt(t.slice(6).split(/\s+/)[0] ?? "", 10);
        if (Number.isFinite(num))
            return Math.min(Math.max(num, 1), 1440);
    }
    return 30;
}
function isPureIntervalCron(scheduleCron) {
    const t = scheduleCron.trim();
    if (t.startsWith("every "))
        return true;
    const parts = t.split(/\s+/);
    return parts.length === 5 && parts[0].startsWith("*/") && parts[1] === "*" && parts[2] === "*" && parts[3] === "*" && parts[4] === "*";
}
function matchCronPart(part, value, isDow) {
    const p = part.trim();
    if (p === "*")
        return true;
    if (p.startsWith("*/")) {
        const step = Number.parseInt(p.slice(2), 10);
        return Number.isFinite(step) && step > 0 && value % step === 0;
    }
    if (p.includes("-")) {
        const [aRaw, bRaw] = p.split("-", 2);
        let a = Number.parseInt(aRaw ?? "", 10);
        let b = Number.parseInt(bRaw ?? "", 10);
        if (!Number.isFinite(a) || !Number.isFinite(b))
            return false;
        if (isDow) {
            if (a === 7)
                a = 0;
            if (b === 7)
                b = 0;
        }
        return value >= a && value <= b;
    }
    let n = Number.parseInt(p, 10);
    if (!Number.isFinite(n))
        return false;
    if (isDow && n === 7)
        n = 0;
    return value === n;
}
function matchCronField(field, value, isDow) {
    return field.split(",").some((part) => matchCronPart(part, value, isDow));
}
export function cronMatchesLocal(scheduleCron, date) {
    const parts = scheduleCron.trim().split(/\s+/);
    if (parts.length !== 5)
        return false;
    const min = date.getMinutes();
    const hour = date.getHours();
    const dom = date.getDate();
    const month = date.getMonth() + 1;
    const dow = date.getDay(); // 0=Sun..6=Sat
    return (matchCronField(parts[0], min, false)
        && matchCronField(parts[1], hour, false)
        && matchCronField(parts[2], dom, false)
        && matchCronField(parts[3], month, false)
        && matchCronField(parts[4], dow, true));
}
export function describeSchedule(scheduleCron) {
    const t = scheduleCron.trim();
    if (isPureIntervalCron(t))
        return `每 ${parseIntervalMinutes(t)} 分钟`;
    const parts = t.split(/\s+/);
    if (parts.length !== 5)
        return `自定义：${t}`;
    const min = Number.parseInt(parts[0], 10);
    const hour = Number.parseInt(parts[1], 10);
    if (Number.isFinite(min) && Number.isFinite(hour) && parts[2] === "*" && parts[3] === "*") {
        const hh = String(hour).padStart(2, "0");
        const mm = String(min).padStart(2, "0");
        if (parts[4] === "*")
            return `每天 ${hh}:${mm}`;
        if (parts[4] === "1-5")
            return `工作日 ${hh}:${mm}`;
        const dowMap = {
            "0": "每周日",
            "7": "每周日",
            "1": "每周一",
            "2": "每周二",
            "3": "每周三",
            "4": "每周四",
            "5": "每周五",
            "6": "每周六",
        };
        const lbl = dowMap[parts[4]];
        if (lbl)
            return `${lbl} ${hh}:${mm}`;
    }
    return `Cron: ${t}`;
}
export function isCronTaskDue(scheduleCron, now, lastRunAt, enabled = true) {
    if (!enabled)
        return false;
    const t = scheduleCron.trim();
    if (isPureIntervalCron(t)) {
        if (!lastRunAt)
            return true;
        const diffMin = Math.floor((now.getTime() - lastRunAt.getTime()) / 60_000);
        return diffMin >= parseIntervalMinutes(t);
    }
    if (t.split(/\s+/).length === 5) {
        if (!cronMatchesLocal(t, now))
            return false;
        if (lastRunAt
            && lastRunAt.getFullYear() === now.getFullYear()
            && lastRunAt.getMonth() === now.getMonth()
            && lastRunAt.getDate() === now.getDate()
            && lastRunAt.getHours() === now.getHours()
            && lastRunAt.getMinutes() === now.getMinutes()) {
            return false;
        }
        return true;
    }
    if (!lastRunAt)
        return true;
    return Math.floor((now.getTime() - lastRunAt.getTime()) / 60_000) >= parseIntervalMinutes(t);
}
//# sourceMappingURL=cron.js.map
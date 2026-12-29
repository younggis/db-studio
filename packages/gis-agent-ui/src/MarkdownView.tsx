import React from "react";

type MdBlock =
  | { kind: "heading"; level: number; text: string }
  | { kind: "table"; headers: string[]; rows: string[][] }
  | { kind: "bullet"; items: string[] }
  | { kind: "numbered"; items: Array<{ prefix: string; text: string }> }
  | { kind: "quote"; text: string }
  | { kind: "paragraph"; text: string }
  | { kind: "divider" };

function isTableSeparator(line: string): boolean {
  const t = line.trim();
  return t.includes("|") && t.includes("-") && /^[\s|:\-]+$/.test(t);
}

function splitTableRow(line: string): string[] {
  let s = line.trim();
  if (s.startsWith("|")) s = s.slice(1);
  if (s.endsWith("|")) s = s.slice(0, -1);
  return s.split("|").map((c) => c.trim());
}

function parseBlocks(input: string): MdBlock[] {
  const lines = input.replace(/\r\n/g, "\n").split("\n");
  const blocks: MdBlock[] = [];
  let i = 0;

  while (i < lines.length) {
    const trimmed = lines[i]!.trim();
    if (!trimmed) {
      i += 1;
      continue;
    }
    if (/^(-{3,}|\*{3,})$/.test(trimmed)) {
      blocks.push({ kind: "divider" });
      i += 1;
      continue;
    }
    const headingMatch = /^(#{1,4})\s+(.+)$/.exec(trimmed);
    if (headingMatch) {
      blocks.push({ kind: "heading", level: headingMatch[1]!.length, text: headingMatch[2]!.trim() });
      i += 1;
      continue;
    }
    if (trimmed.includes("|") && i + 1 < lines.length && isTableSeparator(lines[i + 1]!)) {
      const headers = splitTableRow(trimmed);
      i += 2;
      const rows: string[][] = [];
      while (i < lines.length) {
        const rowLine = lines[i]!.trim();
        if (!rowLine || !rowLine.includes("|")) break;
        rows.push(splitTableRow(rowLine));
        i += 1;
      }
      blocks.push({ kind: "table", headers, rows });
      continue;
    }
    if (trimmed.startsWith(">")) {
      const quoteLines: string[] = [];
      while (i < lines.length && lines[i]!.trim().startsWith(">")) {
        quoteLines.push(lines[i]!.trim().replace(/^>\s?/, ""));
        i += 1;
      }
      blocks.push({ kind: "quote", text: quoteLines.join("\n") });
      continue;
    }
    if (/^[-*•]\s+/.test(trimmed)) {
      const items: string[] = [];
      while (i < lines.length && /^[-*•]\s+/.test(lines[i]!.trim())) {
        items.push(lines[i]!.trim().replace(/^[-*•]\s+/, ""));
        i += 1;
      }
      blocks.push({ kind: "bullet", items });
      continue;
    }
    if (/^\d{1,3}[.)]\s+/.test(trimmed)) {
      const items: Array<{ prefix: string; text: string }> = [];
      while (i < lines.length) {
        const m = /^(\d{1,3}[.)])\s+(.+)$/.exec(lines[i]!.trim());
        if (!m) break;
        items.push({ prefix: m[1]!, text: m[2]! });
        i += 1;
      }
      blocks.push({ kind: "numbered", items });
      continue;
    }
    blocks.push({ kind: "paragraph", text: trimmed });
    i += 1;
  }
  return blocks;
}

function renderInline(text: string): React.ReactNode[] {
  const nodes: React.ReactNode[] = [];
  const tokenRe = /(\*\*[^*]+\*\*|`[^`]+`)/g;
  let lastIndex = 0;
  let match: RegExpExecArray | null;
  let key = 0;

  while ((match = tokenRe.exec(text)) !== null) {
    if (match.index > lastIndex) {
      nodes.push(text.slice(lastIndex, match.index));
    }
    const token = match[0];
    if (token.startsWith("**") && token.endsWith("**")) {
      nodes.push(<strong key={`b-${key++}`}>{token.slice(2, -2)}</strong>);
    } else if (token.startsWith("`") && token.endsWith("`")) {
      nodes.push(<code key={`c-${key++}`} className="sh-md-code">{token.slice(1, -1)}</code>);
    } else {
      nodes.push(token);
    }
    lastIndex = match.index + token.length;
  }
  if (lastIndex < text.length) {
    nodes.push(text.slice(lastIndex));
  }
  return nodes;
}

export default function MarkdownView({ content }: { content: string }) {
  const blocks = React.useMemo(() => parseBlocks(content), [content]);
  if (blocks.length === 0) return null;

  return (
    <div className="sh-md-view">
      {blocks.map((block, idx) => {
        switch (block.kind) {
          case "heading":
            return (
              <div key={idx} className={`sh-md-h sh-md-h${block.level}`}>
                {renderInline(block.text)}
              </div>
            );
          case "divider":
            return <hr key={idx} className="sh-md-hr" />;
          case "paragraph":
            return (
              <p key={idx} className="sh-md-p">
                {renderInline(block.text)}
              </p>
            );
          case "quote":
            return (
              <blockquote key={idx} className="sh-md-quote">
                {renderInline(block.text)}
              </blockquote>
            );
          case "bullet":
            return (
              <ul key={idx} className="sh-md-ul">
                {block.items.map((item, j) => (
                  <li key={j}>{renderInline(item)}</li>
                ))}
              </ul>
            );
          case "numbered":
            return (
              <ol key={idx} className="sh-md-ol">
                {block.items.map((item, j) => (
                  <li key={j}>{renderInline(item.text)}</li>
                ))}
              </ol>
            );
          case "table":
            return (
              <div key={idx} className="sh-md-table-wrap">
                <table className="sh-md-table">
                  <thead>
                    <tr>
                      {block.headers.map((h, j) => (
                        <th key={j}>{renderInline(h)}</th>
                      ))}
                    </tr>
                  </thead>
                  <tbody>
                    {block.rows.map((row, r) => (
                      <tr key={r}>
                        {block.headers.map((_, c) => (
                          <td key={c}>{renderInline(row[c] ?? "")}</td>
                        ))}
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            );
        }
      })}
    </div>
  );
}

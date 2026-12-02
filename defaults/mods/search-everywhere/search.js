export const HISTORY_ROWS = 512;
export const CHUNK_ROWS = 32;
export const RESULT_LIMIT = 40;
export const QUERY_LIMIT = 120;
const PREVIEW_TAIL = 54;

export function literalPattern(query) {
  return new RegExp(query.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "iu");
}

function preview(text, start, length) {
  const from = Math.max(0, start - 28);
  const to = Math.min(text.length, start + length + PREVIEW_TAIL);
  const visible = text.slice(from, to).replace(/[\x00-\x1f\x7f-\x9f‪-‮⁦-⁩]/g, " ").trim();
  return `${from > 0 ? "…" : ""}${visible}${to < text.length ? "…" : ""}`;
}

// Scan newest rows first. Carry the start of the next soft-wrapped line
// across chunks. Emit at most one result per row where a match starts.
export function scanRows(rows, from, pattern, next = "") {
  const matches = [];
  for (let i = rows.length - 1; i >= 0; i--) {
    const row = rows[i];
    let end = row.cells.length;
    // Empty cells at a hard line end are padding, not typed spaces.
    if (!row.wrapped) while (end && !row.cells[end - 1].text) end--;
    const cells = row.cells.slice(0, end).map((cell) => cell.text || " ").join("");
    const text = row.wrapped ? cells + next : cells;
    const match = pattern.exec(text);
    if (match && match.index < cells.length) {
      matches.push({ row: from + i, preview: preview(text, match.index, match[0].length) });
    }
    next = text.slice(0, QUERY_LIMIT + PREVIEW_TAIL);
  }
  return { matches, next };
}

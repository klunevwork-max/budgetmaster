import { useState, useEffect, useCallback } from "react";
import { invoke } from "@tauri-apps/api/core";
import { AmountInput, DRAFT_BG, DateText, DeleteButton, formatInput, whole } from "./ui";

type Line = {
  id: number;
  owner: string;
  region: string;
  region_name: string;
  bank_name: string | null;
  place: string;
  name: string | null;
  currency: string;
  is_tax: boolean;
};

type Snapshot = {
  id: number;
  line_id: number;
  line_label: string;
  date: string;
  currency: string;
  amount: string;
  is_draft: boolean;
};

type CopyResult = { created: number; skipped_existing: number; skipped_closed: number; skipped_empty: number };

const todayStr = () => new Date().toLocaleDateString("sv-SE");

const fLbl = { display: "flex" as const, flexDirection: "column" as const, gap: 4, fontSize: 12, color: "#6b7280" };
const fSel = { padding: "6px 10px", borderRadius: 6, border: "1px solid #d1d5db", background: "#f9fafb", color: "#111827", font: "inherit", fontSize: 13, minWidth: 150 };
const chip = (on: boolean) => ({
  display: "flex" as const, alignItems: "center" as const, gap: 8, cursor: "pointer", userSelect: "none" as const,
  padding: "7px 14px", borderRadius: 999, fontSize: 13, fontWeight: 600 as const, color: on ? "#854d0e" : "#4b5563",
  background: on ? DRAFT_BG : "#f3f4f6", border: `1px solid ${on ? "#fbbf24" : "#d1d5db"}`,
});
const badge = (on: boolean) => ({
  minWidth: 22, textAlign: "center" as const, padding: "1px 7px", borderRadius: 999, fontSize: 12, fontWeight: 700 as const,
  background: on ? "#f59e0b" : "#e5e7eb", color: on ? "#fff" : "#6b7280", fontVariantNumeric: "tabular-nums" as const,
});

export function SnapshotsMatrixTab({ hide }: { hide: boolean }) {
  const [lines, setLines] = useState<Line[]>([]);
  const [snapshots, setSnapshots] = useState<Snapshot[]>([]);
  
  const [startDate, setStartDate] = useState("2026-01-01");
  const [endDate, setEndDate] = useState(todayStr());
  const [hideZeros, setHideZeros] = useState(true);
  // фильтры: «осталось внести» (только черновики) + по владельцу, стране, валюте
  const [onlyDrafts, setOnlyDrafts] = useState(false);
  const [fOwner, setFOwner] = useState("");
  const [fRegion, setFRegion] = useState("");
  const [fCur, setFCur] = useState("");

  const [editingCell, setEditingCell] = useState<{ lineId: number; date: string } | null>(null);
  const [editValue, setEditValue] = useState("");

  const [copyDate, setCopyDate] = useState(todayStr());
  const [info, setInfo] = useState("");
  const [msg, setMsg] = useState("");

  const loadData = useCallback(async () => {
    try {
      const l = await invoke<Line[]>("list_lines");
      const s = await invoke<Snapshot[]>("list_snapshots");
      setLines(l);
      setSnapshots(s);
    } catch (e) {
      setMsg(String(e));
    }
  }, []);

  useEffect(() => {
    loadData();
  }, [loadData]);

  async function act(fn: () => Promise<unknown>) {
    setMsg("");
    try {
      await fn();
      await loadData();
    } catch (e) {
      setMsg(String(e));
    }
  }

  const allRawDates = Array.from(new Set(snapshots.map((s) => s.date))).sort();
  
  const datesList = allRawDates.filter((d) => {
    if (startDate && d < startDate) return false;
    if (endDate && d > endDate) return false;
    return true;
  });

  const effectiveDates = datesList.length > 0 ? datesList : (allRawDates.length > 0 ? allRawDates : [todayStr()]);

  const directMap = new Map<string, Snapshot>();
  for (const s of snapshots) {
    directMap.set(`${s.line_id}_${s.date}`, s);
  }

  // ячейки-черновики: строка + дата, на которую остаток внесён не подтверждённым
  const draftCells = new Set(snapshots.filter((s) => s.is_draft).map((s) => `${s.line_id}|${s.date}`));

  const getResolvedCell = (lineId: number, targetDate: string) => {
    const relevantDates = allRawDates.filter((d) => d <= targetDate);
    for (let i = relevantDates.length - 1; i >= 0; i--) {
      const d = relevantDates[i];
      const found = directMap.get(`${lineId}_${d}`);
      if (found) {
        const isReal = d === targetDate;
        return {
          amount: found.amount,
          is_draft: found.is_draft,
          isReal,
        };
      }
    }
    return null;
  };

  async function handleSaveCell(lineId: number, date: string, val: string) {
    try {
      const existing = directMap.get(`${lineId}_${date}`);
      if (val.trim() === "") {
        if (existing) {
          await invoke("delete_snapshot", { id: existing.id });
        }
      } else {
        if (existing) {
          await invoke("update_snapshot", { id: existing.id, lineId, date, amount: val });
        } else {
          await invoke("add_snapshot", { lineId, date, amount: val });
        }
      }
      setEditingCell(null);
      await loadData();
    } catch (e) {
      setMsg(String(e));
    }
  }

  async function handleCopyBalances() {
    setMsg("");
    setInfo("");
    try {
      const r = await invoke<CopyResult>("copy_balances", { date: copyDate });
      setInfo(
        `Создано черновиков на ${copyDate}: ${r.created}. Пропущено: уже есть — ${r.skipped_existing}, закрытые — ${r.skipped_closed}, без истории — ${r.skipped_empty}.`
      );
      await loadData();
    } catch (e) {
      setMsg(String(e));
    }
  }

  const draftDates = Array.from(new Set(snapshots.filter((r) => r.is_draft).map((r) => r.date))).sort().reverse();

  const visibleLines = lines.filter((l) => {
    if (fOwner && l.owner !== fOwner) return false;
    if (fRegion && l.region !== fRegion) return false;
    if (fCur && l.currency !== fCur) return false;
    if (onlyDrafts && !effectiveDates.some((d) => draftCells.has(`${l.id}|${d}`))) return false;
    if (!hideZeros) return true;
    let hasNonZero = false;
    for (const d of effectiveDates) {
      const res = getResolvedCell(l.id, d);
      if (res && res.amount !== null) {
        const cleanVal = res.amount.replace(/\s/g, "").replace(",", ".");
        const num = parseFloat(cleanVal);
        if (!isNaN(num) && num !== 0) {
          hasNonZero = true;
          break;
        }
      }
    }
    return hasNonZero;
  });

  const owners = Array.from(new Set(lines.map((l) => l.owner).filter(Boolean))).sort();
  const regions = Array.from(new Map(lines.map((l) => [l.region, l.region_name])).entries()).sort((a, b) => a[1].localeCompare(b[1]));
  const currencies = Array.from(new Set(lines.map((l) => l.currency)));
  const filtersOn = onlyDrafts || fOwner !== "" || fRegion !== "" || fCur !== "";
  // сколько черновиков осталось внести в текущем периоде (без учёта «скрывать нули»)
  const remaining = lines
    .filter((l) => (!fOwner || l.owner === fOwner) && (!fRegion || l.region === fRegion) && (!fCur || l.currency === fCur))
    .reduce((acc, l) => acc + effectiveDates.filter((d) => draftCells.has(`${l.id}|${d}`)).length, 0);
  // в режиме черновиков оставляем только те даты, где черновики и есть
  const visibleDates = onlyDrafts
    ? effectiveDates.filter((d) => visibleLines.some((l) => draftCells.has(`${l.id}|${d}`)))
    : effectiveDates;

  return (
    <div style={{ padding: "8px 4px", fontFamily: "inherit" }}>
      {msg && <div style={{ padding: 12, marginBottom: 16, background: "#fee2e2", color: "#b91c1c", borderRadius: 8 }}>{msg}</div>}

      {/* Панель управления и копирования */}
      <div style={{ background: "#ffffff", border: "1px solid #e5e7eb", borderRadius: 12, padding: "16px 20px", marginBottom: 20, boxShadow: "0 1px 3px rgba(0,0,0,0.05)", display: "flex", flexWrap: "wrap", gap: 24, alignItems: "center" }}>
        <div style={{ display: "flex", gap: 16, alignItems: "center" }}>
          <div>
            <label style={{ display: "block", fontSize: 12, color: "#6b7280", marginBottom: 4 }}>Период с</label>
            <DateText
              value={startDate}
              onChange={setStartDate}
              style={{ padding: "6px 10px", borderRadius: 6, border: "1px solid #d1d5db", background: "#f9fafb" }}
            />
          </div>
          <div>
            <label style={{ display: "block", fontSize: 12, color: "#6b7280", marginBottom: 4 }}>по</label>
            <DateText
              value={endDate}
              onChange={setEndDate}
              style={{ padding: "6px 10px", borderRadius: 6, border: "1px solid #d1d5db", background: "#f9fafb" }}
            />
          </div>
        </div>

        <div style={{ borderLeft: "1px solid #e5e7eb", paddingLeft: 24, display: "flex", alignItems: "center", gap: 16, flexWrap: "wrap" }}>
          <div>
            <label style={{ display: "block", fontSize: 12, color: "#6b7280", marginBottom: 4 }}>Скопировать балансы на дату</label>
            <DateText
              value={copyDate}
              onChange={setCopyDate}
              style={{ padding: "6px 10px", borderRadius: 6, border: "1px solid #d1d5db", background: "#f9fafb" }}
            />
          </div>
          <div style={{ paddingTop: 18 }}>
            <button onClick={handleCopyBalances} style={{ background: "#2563eb", color: "#fff", border: "none", padding: "7px 14px", borderRadius: 6, cursor: "pointer", fontWeight: 500 }}>
              Скопировать балансы
            </button>
          </div>
        </div>

        <div style={{ borderLeft: "1px solid #e5e7eb", paddingLeft: 24, paddingTop: 18 }}>
          <label style={{ display: "flex", alignItems: "center", gap: 8, cursor: "pointer", fontSize: 13, fontWeight: 500, color: "#374151" }}>
            <input type="checkbox" checked={hideZeros} onChange={(e) => setHideZeros(e.target.checked)} style={{ width: 16, height: 16 }} />
            Скрывать нулевые строки
          </label>
        </div>
      </div>

      {info && <div style={{ padding: "10px 14px", marginBottom: 16, background: "#eff6ff", color: "#1e40af", borderRadius: 8, fontSize: 14 }}>{info}</div>}

      {/* Фильтры */}
      <div style={{ background: "#ffffff", border: "1px solid #e5e7eb", borderRadius: 12, padding: "12px 20px", marginBottom: 20, boxShadow: "0 1px 3px rgba(0,0,0,0.05)", display: "flex", flexWrap: "wrap", gap: 16, alignItems: "end" }}>
        <label style={fLbl}>
          Владелец
          <select style={fSel} value={fOwner} onChange={(e) => setFOwner(e.target.value)}>
            <option value="">все владельцы</option>
            {owners.map((o) => <option key={o} value={o}>{o}</option>)}
          </select>
        </label>
        <label style={fLbl}>
          Страна
          <select style={fSel} value={fRegion} onChange={(e) => setFRegion(e.target.value)}>
            <option value="">все страны</option>
            {regions.map(([code, name]) => <option key={code} value={code}>{name}</option>)}
          </select>
        </label>
        <label style={fLbl}>
          Валюта
          <select style={fSel} value={fCur} onChange={(e) => setFCur(e.target.value)}>
            <option value="">все валюты</option>
            {currencies.map((c) => <option key={c} value={c}>{c}</option>)}
          </select>
        </label>

        <div style={{ borderLeft: "1px solid #e5e7eb", paddingLeft: 16, display: "flex", alignItems: "center", gap: 12, flexWrap: "wrap" }}>
          <label style={chip(onlyDrafts)} title="Только позиции и даты, где остаток внесён черновиком — то, что осталось подтвердить">
            <input type="checkbox" checked={onlyDrafts} onChange={(e) => setOnlyDrafts(e.target.checked)} style={{ width: 15, height: 15, accentColor: "#f59e0b" }} />
            ✏️ Осталось внести
            <span style={badge(onlyDrafts && remaining > 0)}>{remaining}</span>
          </label>

          {filtersOn && (
            <button
              onClick={() => { setOnlyDrafts(false); setFOwner(""); setFRegion(""); setFCur(""); }}
              style={{ background: "none", border: "1px solid #d1d5db", color: "#4b5563", padding: "7px 14px", borderRadius: 999, cursor: "pointer", fontSize: 13 }}
            >
              Сбросить фильтры
            </button>
          )}
        </div>
      </div>

      {/* Управление черновиками */}
      {draftDates.length > 0 && (
        <div style={{ display: "flex", flexDirection: "column", gap: 8, marginBottom: 20 }}>
          {draftDates.map((d) => (
            <div key={d} style={{ display: "flex", justifyContent: "space-between", alignItems: "center", background: DRAFT_BG, border: "1px solid #fde047", padding: "10px 16px", borderRadius: 8 }}>
              <span style={{ fontWeight: 500, color: "#854d0e" }}>
                ⚠️ Черновики на {d}: {snapshots.filter((r) => r.is_draft && r.date === d).length} счетов
              </span>
              <div style={{ display: "flex", gap: 10 }}>
                <button 
                  onClick={() => act(() => invoke("confirm_drafts", { date: d }))}
                  style={{ background: "#16a34a", color: "#fff", border: "none", padding: "6px 12px", borderRadius: 6, cursor: "pointer", fontSize: 13, fontWeight: 500 }}
                >
                  Подтвердить все на {d}
                </button>
                <DeleteButton 
                  text="Удалить черновики" 
                  onConfirm={() => { void act(() => invoke("discard_drafts", { date: d })); }} 
                />
              </div>
            </div>
          ))}
        </div>
      )}

      {/* Таблица */}
      <div style={{ background: "#ffffff", border: "1px solid #e5e7eb", borderRadius: 12, boxShadow: "0 1px 3px rgba(0,0,0,0.05)", overflow: "hidden" }}>
        <div style={{ padding: "16px 20px", borderBottom: "1px solid #e5e7eb", background: "#fdfdfd", display: "flex", justifyContent: "space-between", alignItems: "center" }}>
          <h3 style={{ margin: 0, fontSize: 16, color: "#111827" }}>Матрица динамики позиций</h3>
          <span style={{ fontSize: 13, color: "#6b7280" }}>✏️ — редактировать остаток · «Осталось внести» покажет незаполненные черновики</span>
        </div>

        <div style={{ overflowX: "auto", maxHeight: "70vh" }}>
          <table style={{ width: "100%", borderCollapse: "collapse", textAlign: "left", fontSize: 13, whiteSpace: "nowrap" }}>
            <thead>
              <tr style={{ background: "#f9fafb", color: "#4b5563", borderBottom: "2px solid #e5e7eb", position: "sticky", top: 0, zIndex: 10 }}>
                <th style={{ padding: "12px 16px", position: "sticky", left: 0, background: "#f9fafb", zIndex: 11, borderRight: "1px solid #e5e7eb" }}>Место хранения</th>
                <th style={{ padding: "12px 16px" }}>Валюта</th>
                {visibleDates.map((d) => (
                  <th key={d} style={{ padding: "12px 16px", textAlign: "right", borderLeft: "1px solid #f3f4f6" }}>{d}</th>
                ))}
              </tr>
            </thead>
            <tbody>
              {visibleLines.map((l) => (
                <tr key={l.id} style={{ borderBottom: "1px solid #f3f4f6" }}>
                  <td style={{ padding: "10px 16px", position: "sticky", left: 0, background: "#fff", zIndex: 5, borderRight: "1px solid #e5e7eb", fontWeight: 500 }}>
                    {l.region_name} · {l.bank_name ?? "Наличные"} · {l.owner || "—"} {l.name ? `(${l.name})` : ""} {l.is_tax && <span style={{ color: "#b91c1c", fontWeight: 600, fontSize: 11, marginLeft: 4 }}>[Налог]</span>}
                  </td>
                  <td style={{ padding: "10px 16px" }}>
                    <span style={{ background: "#e5e7eb", padding: "2px 6px", borderRadius: 4, fontSize: 11 }}>{l.currency}</span>
                  </td>
                  {visibleDates.map((d) => {
                    const resolved = getResolvedCell(l.id, d);
                    const isEditing = editingCell?.lineId === l.id && editingCell?.date === d;

                    let bg = undefined;
                    if (resolved?.is_draft) bg = DRAFT_BG;
                    if (isEditing) bg = "#eff6ff";

                    return (
                      <td 
                        key={d} 
                        style={{ 
                          padding: "8px 12px", 
                          textAlign: "right", 
                          borderLeft: "1px solid #f3f4f6", 
                          background: bg,
                          fontWeight: resolved?.isReal ? 600 : 400,
                          color: resolved?.isReal ? "#111827" : "#9ca3af",
                          position: "relative"
                        }}
                      >
                        {isEditing ? (
                          <div style={{ display: "flex", alignItems: "center", justifyContent: "flex-end", gap: 4 }}>
                            <AmountInput
                              autoFocus
                              value={editValue}
                              onChange={setEditValue}
                              onKeyDown={(e) => {
                                if (e.key === "Enter") handleSaveCell(l.id, d, editValue);
                                if (e.key === "Escape") setEditingCell(null);
                              }}
                              title="Сумма целая; разделители тысяч проставляются при вводе"
                              style={{ width: 110, padding: "4px 6px", borderRadius: 4, border: "1px solid #2563eb", outline: "none", background: "#fff", color: "#111827", font: "inherit" }}
                            />
                            {/* Кнопка Подтвердить (Галочка) */}
                            <button
                              onClick={() => handleSaveCell(l.id, d, editValue)}
                              title="Сохранить"
                              style={{ background: "#16a34a", color: "#fff", border: "none", borderRadius: 4, width: 22, height: 22, cursor: "pointer", display: "flex", alignItems: "center", justifyContent: "center", fontSize: 11 }}
                            >
                              ✓
                            </button>
                            {/* Кнопка Отменить (Крестик) */}
                            <button
                              onClick={() => setEditingCell(null)}
                              title="Отменить"
                              style={{ background: "#dc2626", color: "#fff", border: "none", borderRadius: 4, width: 22, height: 22, cursor: "pointer", display: "flex", alignItems: "center", justifyContent: "center", fontSize: 11 }}
                            >
                              ✕
                            </button>
                          </div>
                        ) : (
                          <div style={{ display: "flex", justifyContent: "flex-end", alignItems: "center", gap: 6 }}>
                            <span>{hide && resolved?.amount != null ? "••••" : resolved?.amount ? whole(resolved.amount) : "—"}</span>
                            <button
                              onClick={(e) => {
                                e.stopPropagation();
                                setEditingCell({ lineId: l.id, date: d });
                                const direct = directMap.get(`${l.id}_${d}`);
                                setEditValue(formatInput(whole(direct?.amount ?? resolved?.amount ?? "")));
                              }}
                              title="Редактировать остаток"
                              style={{
                                background: "none",
                                border: "none",
                                cursor: "pointer",
                                padding: "2px 4px",
                                fontSize: "12px",
                                opacity: 0.4,
                                borderRadius: 4
                              }}
                              onMouseEnter={(e) => e.currentTarget.style.opacity = "1"}
                              onMouseLeave={(e) => e.currentTarget.style.opacity = "0.4"}
                            >
                              ✏️
                            </button>
                          </div>
                        )}
                      </td>
                    );
                  })}
                </tr>
              ))}
              {(visibleLines.length === 0 || visibleDates.length === 0) && (
                <tr>
                  <td colSpan={visibleDates.length + 2} style={{ padding: 24, textAlign: "center", color: "#6b7280" }}>
                    {onlyDrafts && remaining === 0
                      ? "Черновиков нет — всё внесено и подтверждено 🎉"
                      : (
                        <>
                          Нет позиций под текущие фильтры.
                          {filtersOn && (
                            <button
                              onClick={() => { setOnlyDrafts(false); setFOwner(""); setFRegion(""); setFCur(""); setHideZeros(false); }}
                              style={{ marginLeft: 10, background: "none", border: "1px solid #d1d5db", color: "#2563eb", padding: "4px 10px", borderRadius: 6, cursor: "pointer", fontSize: 13 }}
                            >
                              Показать всё
                            </button>
                          )}
                        </>
                      )}
                  </td>
                </tr>
              )}
            </tbody>
          </table>
        </div>
      </div>
    </div>
  );
}

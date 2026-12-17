import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { DateText, today } from "./ui";

export type RateRow = {
  resolved_for_date: string;
  currency: string;
  rate_scaled: number;
  source_date: string;
  source: string;
};
type RateRefresh = { requested: number; fetched: number; failed: string[]; offline: boolean; skipped: boolean };

const CURRENCIES = ["USD", "EUR", "RUB"];
const COLORS: Record<string, string> = { USD: "#60a5fa", EUR: "#fbbf24", RUB: "#34d399" };

const rInput = { padding: "6px 10px", borderRadius: 6, border: "1px solid #4b5563", background: "#1f2937", color: "#f3f4f6", fontSize: 14 };
const rLabel = { fontSize: 12, color: "#9ca3af", display: "flex", flexDirection: "column" as const, gap: 4 };
const rBtn = { padding: "6px 14px", borderRadius: 6, border: "none", background: "#2563eb", color: "#fff", cursor: "pointer", fontSize: 14 };
const rBtnGhost = { ...rBtn, background: "#1f2937", border: "1px solid #4b5563", color: "#e5e7eb" };
const rTh = { padding: "8px 10px", textAlign: "left" as const, color: "#9ca3af", fontWeight: 600, fontSize: 12, borderBottom: "1px solid #374151", position: "sticky" as const, top: 0, background: "#111827" };
const rThR = { ...rTh, textAlign: "right" as const };
const rTd = { padding: "8px 10px", fontSize: 13, borderBottom: "1px solid #1f2937" };
const rTdR = { ...rTd, textAlign: "right" as const, fontVariantNumeric: "tabular-nums" as const };

const WINDOWS: [string, number | null][] = [
  ["30 дней", 30], ["90 дней", 90], ["полгода", 182], ["год", 365], ["2 года", 730], ["всё", null],
];

function daysAgo(n: number): string {
  const d = new Date();
  d.setDate(d.getDate() - n);
  return d.toLocaleDateString("sv-SE");
}

const toDay = (iso: string) => Date.parse(iso + "T00:00:00Z");
const fmtRate = (v: number) => v.toFixed(v < 10 ? 4 : 2);
const fmtPct = (v: number) => `${v > 0 ? "+" : ""}${v.toFixed(2)}%`;
const fmtDateShort = (iso: string) => iso.slice(8, 10) + "." + iso.slice(5, 7);
const fmtDateFull = (iso: string) => iso.slice(8, 10) + "." + iso.slice(5, 7) + "." + iso.slice(0, 4);

type Pt = { date: string; v: number; approx: boolean };
type Series = { cur: string; pts: Pt[]; color: string };

/** линия по кэшу: одна точка на дату курса */
function seriesOf(rows: RateRow[], cur: string): Pt[] {
  return rows
    .filter((r) => r.currency === cur)
    .map((r) => ({
      date: r.resolved_for_date,
      v: r.rate_scaled / 1_000_000,
      approx: r.source !== "nbrk" || r.source_date !== r.resolved_for_date,
    }))
    .sort((a, b) => (a.date < b.date ? -1 : 1));
}

function statsOf(pts: Pt[]) {
  if (pts.length === 0) return null;
  let min = pts[0], max = pts[0], sum = 0;
  for (const p of pts) {
    if (p.v < min.v) min = p;
    if (p.v > max.v) max = p;
    sum += p.v;
  }
  const last = pts[pts.length - 1], first = pts[0];
  return {
    last, first, min, max,
    avg: sum / pts.length,
    changePct: ((last.v - first.v) / first.v) * 100,
  };
}

const W = 900, H = 340, PAD = { l: 58, r: 14, t: 14, b: 30 };

type Mode = "idx" | "abs" | "own";

/** SVG-график курсов: линия на валюту, перекрестье с подсказкой при наведении */
function Chart({ series, mode }: { series: Series[]; mode: Mode }) {
  const [hover, setHover] = useState<string | null>(null);
  const svg = useRef<SVGSVGElement | null>(null);

  const dates = useMemo(() => Array.from(new Set(series.flatMap((s) => s.pts.map((p) => p.date)))).sort(), [series]);
  const t0 = dates.length ? toDay(dates[0]) : 0;
  const t1 = dates.length ? toDay(dates[dates.length - 1]) : 1;
  const span = Math.max(1, t1 - t0);

  // «к началу периода» — общая шкала и все линии стартуют со 100;
  // «форма» — у каждой валюты своя шкала по высоте графика (сравниваем форму, а не величину)
  const scaled = useMemo(() => series.map((s) => {
    const base = s.pts[0]?.v ?? 1;
    const lo = Math.min(...s.pts.map((p) => p.v), base);
    const hi = Math.max(...s.pts.map((p) => p.v), base);
    const k = hi > lo ? (hi - lo) : 1;
    return {
      ...s,
      line: s.pts.map((p) => ({
        ...p,
        y: mode === "abs" ? p.v : mode === "own" ? 12 + ((p.v - lo) / k) * 86 : (p.v / base) * 100,
      })),
    };
  }), [series, mode]);

  const all = scaled.flatMap((s) => s.line.map((p) => p.y));
  let lo = all.length ? Math.min(...all) : 0;
  let hi = all.length ? Math.max(...all) : 1;
  if (lo === hi) { lo -= Math.max(0.5, lo * 0.02); hi += Math.max(0.5, hi * 0.02); }
  const pad = (hi - lo) * 0.08;
  lo -= pad; hi += pad;

  const X = (d: string) => PAD.l + ((toDay(d) - t0) / span) * (W - PAD.l - PAD.r);
  const Y = (v: number) => H - PAD.b - ((v - lo) / (hi - lo)) * (H - PAD.t - PAD.b);

  const ticksY: number[] = [];
  const stepY = niceStep((hi - lo) / 5);
  for (let v = Math.ceil(lo / stepY) * stepY; v <= hi; v += stepY) ticksY.push(v);
  const ticksX: string[] = [];
  const wantX = Math.min(6, dates.length);
  for (let i = 0; i < wantX; i++) ticksX.push(dates[Math.round((i * (dates.length - 1)) / Math.max(1, wantX - 1))]);

  const hovered = hover ? scaled.map((s) => ({ cur: s.cur, color: s.color, pt: s.pts.filter((p) => p.date === hover)[0] ?? null })) : [];
  const prevOf = (cur: string, date: string): Pt | null => {
    const pts = series.find((s) => s.cur === cur)?.pts ?? [];
    const i = pts.findIndex((p) => p.date === date);
    return i > 0 ? pts[i - 1] : null;
  };

  return (
    <div style={{ position: "relative" }}>
      <svg
        ref={svg}
        data-testid="rate-chart"
        viewBox={`0 0 ${W} ${H}`}
        style={{ width: "100%", height: "auto", display: "block", background: "#0b1220", borderRadius: 10, border: "1px solid #1f2937" }}
        onMouseMove={(e) => {
          const box = svg.current?.getBoundingClientRect();
          if (!box || dates.length === 0) return;
          const px = ((e.clientX - box.left) / box.width) * W;
          const frac = (px - PAD.l) / (W - PAD.l - PAD.r);
          const t = t0 + Math.min(1, Math.max(0, frac)) * span;
          let best = dates[0];
          for (const d of dates) if (Math.abs(toDay(d) - t) < Math.abs(toDay(best) - t)) best = d;
          setHover(best);
        }}
        onMouseLeave={() => setHover(null)}
      >
        {ticksY.map((v) => (
          <g key={v}>
            <line x1={PAD.l} x2={W - PAD.r} y1={Y(v)} y2={Y(v)} stroke="#1f2937" />
            {/* в режиме «форма» шкала у каждой линии своя — числа на оси смысла не имеют */}
            {mode !== "own" && (
              <text x={PAD.l - 8} y={Y(v) + 4} textAnchor="end" fontSize="11" fill="#6b7280">{mode === "idx" ? v.toFixed(0) : fmtRate(v)}</text>
            )}
          </g>
        ))}
        {ticksX.map((d, i) => (
          <text key={d + i} x={X(d)} y={H - 10} textAnchor="middle" fontSize="11" fill="#6b7280">{fmtDateShort(d)}</text>
        ))}
        {mode === "idx" && (
          <line x1={PAD.l} x2={W - PAD.r} y1={Y(100)} y2={Y(100)} stroke="#374151" strokeDasharray="4 4" />
        )}
        {scaled.map((s) => {
          let dPath = "";
          s.line.forEach((p, i) => { dPath += `${i === 0 ? "M" : "L"}${X(p.date).toFixed(1)},${Y(p.y).toFixed(1)} `; });
          const st = statsOf(s.pts);
          return (
            <g key={s.cur}>
              {s.line.length > 1 && <path d={dPath.trim()} fill="none" stroke={s.color} strokeWidth="2" strokeLinejoin="round" />}
              {s.line.map((p) => (
                <circle key={p.date} cx={X(p.date)} cy={Y(p.y)} r={p.approx ? 1.5 : 2.5} fill={s.color} opacity={p.approx ? 0.45 : 1} />
              ))}
              {st && s.line.length > 0 && (
                <>
                  <circle cx={X(st.min.date)} cy={Y(s.line.find((p) => p.date === st.min.date)?.y ?? 0)} r="4.5" fill="none" stroke={s.color} strokeWidth="1.5" />
                  <circle cx={X(st.max.date)} cy={Y(s.line.find((p) => p.date === st.max.date)?.y ?? 0)} r="4.5" fill={s.color} />
                </>
              )}
            </g>
          );
        })}
        {hover && (
          <>
            <line x1={X(hover)} x2={X(hover)} y1={PAD.t} y2={H - PAD.b} stroke="#4b5563" strokeDasharray="3 3" />
            {hovered.filter((h) => h.pt).map((h) => (
              <circle cx={X(hover)} cy={Y((scaled.find((s) => s.cur === h.cur)?.line.find((p) => p.date === hover)?.y) ?? 0)} r="4" fill={h.color} stroke="#0b1220" strokeWidth="1.5" />
            ))}
          </>
        )}
      </svg>

      {hover && dates.length > 0 && (
        <div style={{ position: "absolute", top: 10, left: X(hover) > W / 2 ? "auto" : 12, right: X(hover) > W / 2 ? 12 : "auto", background: "#111827", border: "1px solid #374151", borderRadius: 8, padding: "8px 12px", fontSize: 12, minWidth: 190, pointerEvents: "none" }}>
          <div style={{ color: "#9ca3af", marginBottom: 6 }}>{fmtDateFull(hover)}</div>
          {hovered.map(({ cur, color, pt }) => {
            const prev = pt ? prevOf(cur, hover) : null;
            const dd = pt && prev ? ((pt.v - prev.v) / prev.v) * 100 : null;
            return (
              <div key={cur} style={{ display: "flex", justifyContent: "space-between", gap: 12, marginBottom: 2 }}>
                <span style={{ color }}><b>{cur}</b></span>
                <span style={{ fontVariantNumeric: "tabular-nums" }}>
                  {pt ? fmtRate(pt.v) : "—"}
                  {dd !== null && dd !== 0 && <span style={{ color: dd > 0 ? "#34d399" : "#f87171", marginLeft: 6 }}>{fmtPct(dd)}</span>}
                  {pt?.approx ? <span style={{ color: "#6b7280", marginLeft: 6 }} title="на дату курса не было, взят ближайший предыдущий">*</span> : null}
                </span>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}

/** шаг шкалы «красивыми» числами: 1, 2, 2.5, 5 × 10^n */
function niceStep(raw: number): number {
  const p = Math.pow(10, Math.floor(Math.log10(Math.max(raw, 1e-9))));
  for (const m of [1, 2, 2.5, 5, 10]) if (raw <= m * p) return m * p;
  return 10 * p;
}

export function RatesTab() {
  const [rows, setRows] = useState<RateRow[]>([]);
  const [msg, setMsg] = useState("");
  const [note, setNote] = useState("");
  const [loading, setLoading] = useState(false);
  const [view, setView] = useState<"chart" | "table">(() => (localStorage.getItem("budgetmaster_rates_view") as "chart" | "table") || "chart");
  const [daysWin, setDaysWin] = useState<number | null>(90);
  const [shown, setShown] = useState<Record<string, boolean>>({ USD: true, EUR: true, RUB: true });
  const [mode, setMode] = useState<Mode>("idx");
  const [from, setFrom] = useState(daysAgo(90));
  const [to, setTo] = useState(today());
  const [prog, setProg] = useState("");
  const unlisten = useRef<UnlistenFn | null>(null);

  const load = useCallback(async () => {
    setRows(await invoke<RateRow[]>("list_exchange_rates"));
  }, []);
  useEffect(() => { load().catch((e) => setMsg(String(e))); }, [load]);

  useEffect(() => { localStorage.setItem("budgetmaster_rates_view", view); }, [view]);

  async function handleFetchRange(f?: string, t?: string) {
    setMsg(""); setNote(""); setProg(""); setLoading(true);
    try {
      unlisten.current = await listen<{ done: number; total: number }>("rates-progress", (e) => setProg(`${e.payload.done}/${e.payload.total}`));
      const r = await invoke<RateRefresh>("fetch_rates_range", { dateFrom: f ?? from, dateTo: t ?? to });
      if (r.offline) setMsg("Не удалось загрузить ни одной даты — проверьте интернет");
      else if (r.fetched === 0 && r.failed.length === 0) setNote(`Все курсы за период уже были в кэше (${r.requested} дат)`);
      else setNote(`Запрошено дат: ${r.requested}, загружено: ${r.fetched}` + (r.failed.length ? `; ошибок: ${r.failed.length} (${r.failed.slice(0, 5).join(", ")}${r.failed.length > 5 ? "…" : ""})` : ""));
      await load();
    } catch (e) {
      setMsg(String(e));
    } finally {
      unlisten.current?.();
      unlisten.current = null;
      setLoading(false);
    }
  }

  const cutoff = daysWin === null ? "" : daysAgo(daysWin - 1);
  const inWindow = rows.filter((r) => !cutoff || r.resolved_for_date >= cutoff);
  const series: Series[] = CURRENCIES.filter((c) => shown[c]).map((c) => ({ cur: c, color: COLORS[c], pts: seriesOf(inWindow, c) }));
  const dayCount = new Set(inWindow.map((r) => r.resolved_for_date)).size;

  // таблица: значения и изменение к предыдущей дате
  const grouped: Record<string, Record<string, { v: number; approx: boolean }>> = {};
  for (const r of inWindow) {
    (grouped[r.resolved_for_date] ??= {})[r.currency] = {
      v: r.rate_scaled / 1_000_000,
      approx: r.source !== "nbrk" || r.source_date !== r.resolved_for_date,
    };
  }
  const dates = Object.keys(grouped).sort().reverse();
  const tableOf = (c: string, d: string) => {
    const x = grouped[d][c];
    if (!x) return "—";
    const prevDate = dates.find((p) => p > d && grouped[p][c]);
    const prev = prevDate ? grouped[prevDate][c] : null;
    const dd = prev ? ((x.v - prev.v) / prev.v) * 100 : null;
    return (
      <>
        {fmtRate(x.v)}
        {x.approx ? " *" : ""}
        {dd !== null && Math.abs(dd) > 0.005 && (
          <span style={{ color: dd > 0 ? "#34d399" : "#f87171", fontSize: 11, marginLeft: 4 }}>
            {dd > 0 ? "▲" : "▼"}{Math.abs(dd).toFixed(2)}%
          </span>
        )}
      </>
    );
  };

  const winFrom = daysWin === null ? "2000-01-01" : daysAgo(daysWin - 1);

  return (
    <div style={{ padding: "24px", color: "#e5e7eb" }}>
      <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", marginBottom: 16, gap: 12, flexWrap: "wrap" }}>
        <div style={{ display: "flex", alignItems: "center", gap: 14 }}>
          <h3 style={{ margin: 0, fontSize: 20 }}>Курсы валют (НБРК)</h3>
          <div style={{ display: "flex", border: "1px solid #374151", borderRadius: 8, overflow: "hidden" }}>
            {([["chart", "📈 График"], ["table", "📅 Таблица"]] as const).map(([k, t]) => (
              <button
                key={k}
                onClick={() => setView(k)}
                style={{ ...rBtn, borderRadius: 0, background: view === k ? "#2563eb" : "#111827", color: view === k ? "#fff" : "#9ca3af" }}
              >{t}</button>
            ))}
          </div>
        </div>
        <div style={{ display: "flex", gap: 10, alignItems: "end", flexWrap: "wrap" }}>
          <label style={rLabel}>Период
            <select style={rInput} value={WINDOWS.findIndex(([, w]) => w === daysWin)} onChange={(e) => setDaysWin(WINDOWS[Number(e.target.value)][1] ?? null)}>
              {WINDOWS.map(([label], i) => <option key={label} value={i}>{label}</option>)}
            </select>
          </label>
          <label style={rLabel}>Загрузка с
            <DateText value={from} onChange={setFrom} style={rInput} />
          </label>
          <label style={rLabel}>по
            <DateText value={to} onChange={setTo} style={rInput} />
          </label>
          <button style={{ ...rBtn, opacity: loading ? 0.6 : 1 }} onClick={() => handleFetchRange()} disabled={loading}>
            {loading ? `Загрузка… ${prog}` : "Загрузить за период"}
          </button>
        </div>
      </div>

      {msg && <p style={{ color: "#f87171", fontSize: 13 }}>{msg}</p>}
      {note && <p style={{ color: "#34d399", fontSize: 13 }}>{note}</p>}

      {view === "chart" && (
        <>
          <div style={{ display: "flex", gap: 10, alignItems: "center", flexWrap: "wrap", marginBottom: 12 }}>
            {CURRENCIES.map((c) => (
              <button
                key={c}
                onClick={() => setShown({ ...shown, [c]: !shown[c] })}
                style={{ ...rBtnGhost, borderColor: shown[c] ? COLORS[c] : "#4b5563", color: shown[c] ? COLORS[c] : "#6b7280", opacity: shown[c] ? 1 : 0.6 }}
              >{shown[c] ? "●" : "○"} {c}</button>
            ))}
            <span style={{ width: 1, height: 22, background: "#374151", margin: "0 4px" }} />
            <select style={rInput} value={mode} onChange={(e) => setMode(e.target.value as Mode)}>
              <option value="idx">Индекс к началу периода = 100</option>
              <option value="abs">В тенге за единицу</option>
              <option value="own">Форма изменений (своя шкала)</option>
            </select>
            {mode === "abs" && series.length > 1 && new Set(series.map((s) => Math.log10(Math.max(...s.pts.map((p) => p.v), 1)))).size > 1 && (
              <span style={{ fontSize: 11, color: "#6b7280" }}>валюты разных порядков — в режиме индекса сравнимее</span>
            )}
          </div>

          {dayCount < 2 ? (
            <div style={{ background: "#111827", border: "1px solid #374151", borderRadius: 12, padding: 24, textAlign: "center", color: "#9ca3af" }}>
              {dayCount === 0 ? "В кэше нет ни одного курса за период." : "За период всего одна дата — линию не построить, расширь период или дозагрузи курсы."}
              <div style={{ marginTop: 12 }}>
                <button style={rBtn} onClick={() => handleFetchRange(winFrom, today())}>Загрузить курс с {fmtDateFull(winFrom)}</button>
              </div>
            </div>
          ) : (
            <>
              <Chart series={series} mode={mode} />
              <div style={{ display: "grid", gridTemplateColumns: `repeat(auto-fit, minmax(240px, 1fr))`, gap: 12, marginTop: 12 }}>
                {series.map((s) => {
                  const st = statsOf(s.pts);
                  if (!st) return <div key={s.cur} style={{ color: "#6b7280", fontSize: 12 }}>{s.cur}: нет данных за период</div>;
                  return (
                    <div key={s.cur} style={{ background: "#111827", border: "1px solid #374151", borderRadius: 10, padding: 14 }}>
                      <div style={{ display: "flex", justifyContent: "space-between", alignItems: "baseline" }}>
                        <b style={{ color: s.color, fontSize: 15 }}>{s.cur}</b>
                        <span style={{ fontSize: 18, fontWeight: 600 }}>{fmtRate(st.last.v)}</span>
                      </div>
                      <div style={{ fontSize: 11, color: "#6b7280", marginBottom: 8 }}>на {fmtDateFull(st.last.date)} · {s.pts.length} точек</div>
                      <table style={{ fontSize: 12, borderCollapse: "collapse", width: "100%" }}>
                        <tbody>
                          <tr><td style={{ color: "#6b7280" }}>за период</td><td style={{ textAlign: "right", color: st.changePct >= 0 ? "#34d399" : "#f87171" }}>{fmtPct(st.changePct)}</td></tr>
                          <tr><td style={{ color: "#6b7280" }}>минимум</td><td style={{ textAlign: "right" }}>{fmtRate(st.min.v)} <span style={{ color: "#6b7280" }}>{fmtDateShort(st.min.date)}</span></td></tr>
                          <tr><td style={{ color: "#6b7280" }}>максимум</td><td style={{ textAlign: "right" }}>{fmtRate(st.max.v)} <span style={{ color: "#6b7280" }}>{fmtDateShort(st.max.date)}</span></td></tr>
                          <tr><td style={{ color: "#6b7280" }}>среднее</td><td style={{ textAlign: "right" }}>{fmtRate(st.avg)}</td></tr>
                        </tbody>
                      </table>
                    </div>
                  );
                })}
              </div>
              <p style={{ fontSize: 11, color: "#6b7280", marginTop: 10 }}>
                Пустоты на линии — даты, курсы которых ещё не загружены: кнопка «Загрузить за период» добьёт их с НБРК.
                Тонкие точки — на эту дату официального курса не было, взят ближайший предыдущий (так же считаются пересчёты баланса).
                {mode === "idx" && " Каждая линия поделена на своё первое значение, пунктир — уровень 100, начало периода."}
                {mode === "abs" && " Шкала одна — тенге за единицу, поэтому тенге и рубль на одном графике различимы с трудом."}
                {mode === "own" && " У каждой валюты своя шкала по высоте: видно форму колебаний, а величина — в карточках под графиком."}
                Кружок — минимум периода, залитая точка — максимум.
              </p>
            </>
          )}
        </>
      )}

      {view === "table" && (
        <div style={{ background: "#111827", border: "1px solid #374151", borderRadius: 12, overflow: "auto", maxHeight: "65vh" }}>
          <table style={{ width: "100%", borderCollapse: "collapse" }}>
            <thead>
              <tr>
                <th style={rTh}>Дата</th>
                {CURRENCIES.map((c) => <th key={c} style={rThR} title="курс в тенге за 1 единицу; ▲▼ — к предыдущей дате курса">{c}</th>)}
              </tr>
            </thead>
            <tbody>
              {dates.map((d) => (
                <tr key={d}>
                  <td style={rTd}>{fmtDateFull(d)}</td>
                  {CURRENCIES.map((c) => <td key={c} style={rTdR}>{tableOf(c, d)}</td>)}
                </tr>
              ))}
              {dates.length === 0 && (
                <tr><td colSpan={4} style={{ ...rTd, textAlign: "center", color: "#6b7280", padding: 20 }}>
                  {cutoff ? "Нет курсов в выбранном окне — расширьте период или загрузите за период." : "Нет сохранённых курсов."}
                </td></tr>
              )}
            </tbody>
          </table>
        </div>
      )}
      <p style={{ fontSize: 11, color: "#6b7280", marginTop: 8 }}>
        * — на эту дату курса НБРК не было (выходной/праздник), показан ближайший предыдущий. Период загрузки — до 400 дней за раз.
      </p>
    </div>
  );
}

import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Amt, DateText, cell, cellR, today } from "./ui";

type Cur = { currency: string; start: string; end: string; delta: string };
type RevalRow = { currency: string; rate_pair: string; bal_start: string; rate_start: string | null; rate_end: string | null; rate_delta: string | null; effect: string | null };
type Movement = { date: string; kind: string; currency: string; amount: string; label: string | null; comment: string | null };
type Flow = { currency: string; income: string; expense: string; deposit: string; loan: string; income_rc: string | null; expense_rc: string | null; deposit_rc: string | null; loan_rc: string | null; net_rc: string | null };
type RateU = { kind: string; currency: string; rate: string; source_date: string; source: string; gap_days: number };
type Report = {
  start_date: string; end_date: string; auto_start: boolean; report_currency: string;
  currencies: Cur[];
  delta_with_reval: string | null; delta_no_reval: string | null; reval_effect: string | null;
  reval_rows: RevalRow[];
  flows: Flow[];
  income_total: string | null; expense_total: string | null; deposit_total: string | null; loan_total: string | null; net_total: string | null;
  movements: Movement[];
  ops_count: number; ops_excluded: number;
  unmarked_with_reval: string | null; unmarked_no_reval: string | null;
  rates: RateU[]; warnings: string[];
};
type Mode = "both" | "with" | "without";

const isDate = (s: string) => /^\d{4}-\d{2}-\d{2}$/.test(s);
const RC_LABELS: Record<string, string> = { KZT: "₸ тенге", USD: "$ доллар", EUR: "€ евро", RUB: "₽ рубль" };
const KIND_LABEL: Record<string, string> = { income: "доход", expense: "расход", deposit: "депозит", loan: "кредит" };
const KIND_STYLE: Record<string, React.CSSProperties> = {
  income: { background: "#e7f6ec", color: "#15803d" },
  expense: { background: "#fdecec", color: "#b91c1c" },
  deposit: { background: "#e8f0fe", color: "#1d4ed8" },
  loan: { background: "#f1eadc", color: "#92400e" },
};

const card = { background: "#ffffff", border: "1px solid #e5e7eb", borderRadius: 12, boxShadow: "0 1px 3px rgba(0,0,0,.05)", overflow: "hidden" as const };
const cardHead = { padding: "12px 20px", borderBottom: "1px solid #e5e7eb", background: "#f9fafb", fontWeight: 600, fontSize: 14, color: "#374151" };
const pad = { padding: "10px 20px" };
const kpiLabel = { fontSize: 11, color: "#6b7280", textTransform: "uppercase" as const, fontWeight: 700, letterSpacing: ".4px", marginBottom: 6 };
const kpiValue = { fontSize: 24, fontWeight: 700, color: "#111827", fontVariantNumeric: "tabular-nums" as const };
const kpiHint = { fontSize: 11, color: "#9ca3af", marginTop: 6 };
const label = { display: "block", fontSize: 12, color: "#6b7280", marginBottom: 4 };
const ctl = { padding: "6px 10px", borderRadius: 6, border: "1px solid #d1d5db", background: "#f9fafb", fontSize: 13, color: "#111827" };

export default function ReportNewTab({ hide }: { hide: boolean }) {
  // дата отчёта по умолчанию — последняя дата заводки (не сегодня): запрос при монтировании
  const [end, setEnd] = useState("");
  const [auto, setAuto] = useState(true);
  const [start, setStart] = useState("");
  const [rc, setRc] = useState("RUB");
  const [noTax, setNoTax] = useState(true);
  const [noRes, setNoRes] = useState(true);
  const [mode, setMode] = useState<Mode>("both");
  const [rep, setRep] = useState<Report | null>(null);
  const [loading, setLoading] = useState(false);
  const [msg, setMsg] = useState("");
  const [showOps, setShowOps] = useState(false);
  const [tip, setTip] = useState<{ x: number; y: number } | null>(null);
  const hoverRef = useRef<HTMLDivElement | null>(null);

  const load = useCallback(async () => {
    if (!isDate(end) || (!auto && !isDate(start))) return;
    setLoading(true);
    try {
      const r = await invoke<Report>("build_report", {
        end, start: auto ? null : start, currency: rc, excludeTaxes: noTax, excludeReserves: noRes,
      });
      setRep(r); setMsg("");
    } catch (e) { setMsg(String(e)); setRep(null); }
    finally { setLoading(false); }
  }, [end, auto, start, rc, noTax, noRes]);

  useEffect(() => {
    invoke<string | null>("default_report_date")
      .then((d) => setEnd(d ?? today()))
      .catch(() => setEnd(today()));
  }, []);

  useEffect(() => { load().catch((e) => setMsg(String(e))); }, [load]);
  useEffect(() => {
    let alive = true;
    let t: number | undefined;
    const un = listen("rates-updated", () => { clearTimeout(t); t = window.setTimeout(() => { if (alive) load().catch((e) => setMsg(String(e))); }, 500); });
    return () => { alive = false; clearTimeout(t); un.then((f) => f()); };
  }, [load]);

  const val = (a: string | null, neg?: boolean) => (a === null ? <span style={{ color: "#9ca3af" }}>н/д</span> : <Amt a={a} hide={hide} neg={neg} />);
  const showWith = mode !== "without";
  const showNo = mode !== "with";
  const rcCur = rep?.report_currency ?? rc;

  return (
    <div style={{ padding: "8px 4px", fontFamily: "inherit" }}>
      <div style={{ marginBottom: 18 }}>
        <h3 style={{ margin: "0 0 6px 0", fontSize: 20, color: "#111827" }}>Отчёт о движении баланса</h3>
        <p style={{ margin: 0, fontSize: 13, color: "#6b7280", lineHeight: 1.5 }}>
          Период (начало, конец]: операции на дату начала не входят, на дату конца входят. Остаток по валюте на дату — сумма последних известных позиций всех счетов. Черновики (жёлтые) в отчёт не входят.
        </p>
      </div>

      {msg && <div style={{ padding: 12, marginBottom: 16, background: "#fee2e2", color: "#b91c1c", borderRadius: 8 }}>{msg}</div>}

      <div style={{ ...card, padding: "16px 20px", marginBottom: 20, display: "flex", flexWrap: "wrap", gap: 16, alignItems: "flex-end" }}>
        <div>
          <label style={label}>Дата отчёта</label>
          <DateText value={end} onChange={setEnd} style={ctl} />
        </div>
        <div>
          <label style={label}>Начало периода</label>
          <DateText value={auto ? (rep?.start_date ?? "") : start} onChange={setStart} disabled={auto}
                    style={{ ...ctl, background: auto ? "#f3f4f6" : "#f9fafb" }} />
        </div>
        <div style={{ borderLeft: "1px solid #e5e7eb", alignSelf: "stretch", margin: "0 4px" }} />
        <div>
          <label style={label}>Валюта отчёта</label>
          <select value={rc} onChange={(e) => setRc(e.target.value)} style={ctl}>
            {Object.entries(RC_LABELS).map(([c, l]) => <option key={c} value={c}>{l}</option>)}
          </select>
        </div>
        <select value={mode} onChange={(e) => setMode(e.target.value as Mode)} style={ctl}>
          <option value="both">С переоценкой и без</option>
          <option value="with">С переоценкой</option>
          <option value="without">Без переоценки</option>
        </select>
        <label style={{ display: "flex", alignItems: "center", gap: 8, cursor: "pointer", fontSize: 13, color: "#374151", paddingBottom: 7 }}>
          <input type="checkbox" checked={auto} style={{ width: 16, height: 16 }}
                 onChange={(e) => { setAuto(e.target.checked); if (!e.target.checked) setStart(rep?.start_date ?? ""); }} />
          Автоначало (предыдущая позиция)
        </label>
        <label style={{ display: "flex", alignItems: "center", gap: 8, cursor: "pointer", fontSize: 13, color: "#374151", paddingBottom: 7 }}>
          <input type="checkbox" checked={noTax} onChange={(e) => setNoTax(e.target.checked)} style={{ width: 16, height: 16 }} />
          исключить налоги
        </label>
        <label style={{ display: "flex", alignItems: "center", gap: 8, cursor: "pointer", fontSize: 13, color: "#374151", paddingBottom: 7 }}>
          <input type="checkbox" checked={noRes} onChange={(e) => setNoRes(e.target.checked)} style={{ width: 16, height: 16 }} />
          исключить резервы (USD/EUR)
        </label>
        {loading && <div style={{ fontSize: 13, color: "#2563eb", fontWeight: 500, paddingBottom: 7 }}>Загрузка курсов и расчёт…</div>}
      </div>

      {rep && (
        <>
          {rep.warnings.length > 0 && (
            <div style={{ background: "#fffbeb", border: "1px solid #fde68a", color: "#92400e", padding: "12px 16px", borderRadius: 8, marginBottom: 20 }}>
              {rep.warnings.map((w, i) => <div key={i} style={{ fontSize: 13 }}>⚠ {w}</div>)}
            </div>
          )}

          {/* KPI */}
          <div style={{ display: "grid", gridTemplateColumns: "repeat(auto-fit, minmax(220px, 1fr))", gap: 16, marginBottom: 24 }}>
            {showWith && (
              <div style={{ ...card, padding: 20 }}>
                <div style={kpiLabel}>Изменение с переоценкой</div>
                <div style={kpiValue}>{val(rep.delta_with_reval)}</div>
                <div style={kpiHint}>{rcCur}, курсы периода</div>
              </div>
            )}
            {showNo && (
              <div style={{ ...card, padding: 20 }}>
                <div style={kpiLabel}>Изменение без переоценки</div>
                <div style={kpiValue}>{val(rep.delta_no_reval)}</div>
                <div style={kpiHint}>по курсу конца периода</div>
              </div>
            )}
            <div style={{ ...card, padding: 20 }}>
              <div style={kpiLabel}>Эффект переоценки</div>
              <div style={kpiValue}>{val(rep.reval_effect)}</div>
              <div style={kpiHint}>разница двух строк выше</div>
            </div>
            <div style={{ ...card, padding: 20 }}>
              <div style={kpiLabel}>Чистый денежный поток</div>
              <div style={kpiValue}>{val(rep.net_total)}</div>
              <div style={kpiHint}>доход − расход + депозиты − кредиты</div>
            </div>
          </div>

          <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 24, marginBottom: 24, alignItems: "start" }}>
            {/* 1. Изменение по валютам */}
            <div style={card}>
              <div style={cardHead}>1. Изменение по валютам ({rep.start_date} → {rep.end_date})</div>
              <table style={{ width: "100%", borderCollapse: "collapse", fontSize: 13 }}>
                <thead>
                  <tr style={{ color: "#6b7280" }}>
                    <th style={{ ...cell, padding: "10px 16px" }}>Валюта</th>
                    <th style={{ ...cellR, padding: "10px 16px" }}>На начало</th>
                    <th style={{ ...cellR, padding: "10px 16px" }}>На конец</th>
                    <th style={{ ...cellR, padding: "10px 16px" }}>Изменение</th>
                  </tr>
                </thead>
                <tbody>
                  {rep.currencies.map((c) => (
                    <tr key={c.currency}>
                      <td style={{ ...cell, padding: "10px 16px", fontWeight: 550 }}>{c.currency}</td>
                      <td style={{ ...cellR, padding: "10px 16px" }}>{val(c.start)}</td>
                      <td style={{ ...cellR, padding: "10px 16px" }}>{val(c.end)}</td>
                      <td style={{ ...cellR, padding: "10px 16px" }}>{val(c.delta)}</td>
                    </tr>
                  ))}
                  {rep.currencies.length === 0 && <tr><td colSpan={4} style={{ padding: 16, textAlign: "center", color: "#6b7280" }}>Нет счетов</td></tr>}
                </tbody>
              </table>
            </div>

            {/* 3. Операции и депозиты */}
            <div style={card} ref={hoverRef}>
              <div style={cardHead}>3. Движения за период (в {rcCur})</div>
              <table style={{ width: "100%", borderCollapse: "collapse", fontSize: 13 }}>
                <tbody>
                  <tr>
                    <td style={{ ...cell, padding: "10px 16px" }}>Доходы</td>
                    <td style={{ ...cellR, padding: "10px 16px", color: "#16a34a" }}>{val(rep.income_total)}</td>
                  </tr>
                  <tr>
                    <td style={{ ...cell, padding: "10px 16px" }}>Расходы</td>
                    <td style={{ ...cellR, padding: "10px 16px", color: "#dc2626" }}>{val(rep.expense_total, true)}</td>
                  </tr>
                  <tr>
                    <td style={{ ...cell, padding: "10px 16px" }}>Начисления по депозитам</td>
                    <td style={{ ...cellR, padding: "10px 16px", color: "#1d4ed8" }}>{val(rep.deposit_total)}</td>
                  </tr>
                  <tr>
                    <td style={{ ...cell, padding: "10px 16px" }}>Платежи по кредитам</td>
                    <td style={{ ...cellR, padding: "10px 16px", color: "#92400e" }}>{val(rep.loan_total, true)}</td>
                  </tr>
                  <tr style={{ background: "#f9fafb" }}>
                    <td style={{ ...cell, padding: "10px 16px", fontWeight: 600 }}>Нетто</td>
                    <td style={{ ...cellR, padding: "10px 16px", fontWeight: 600 }}>{val(rep.net_total)}</td>
                  </tr>
                </tbody>
              </table>
              {rep.flows.some((f) => f.currency !== rc) && (
                <table style={{ width: "100%", borderCollapse: "collapse", fontSize: 13, borderTop: "1px solid #f3f4f6" }}>
                  <thead>
                    <tr style={{ color: "#6b7280" }}>
                      <th style={{ ...cell, padding: "8px 16px" }}>Валюта</th>
                      <th style={{ ...cellR, padding: "8px 16px" }}>Доход</th>
                      <th style={{ ...cellR, padding: "8px 16px" }}>Расход</th>
                      <th style={{ ...cellR, padding: "8px 16px" }}>Депозиты</th>
                      <th style={{ ...cellR, padding: "8px 16px" }}>Кредиты</th>
                      <th style={{ ...cellR, padding: "8px 16px" }}>Итог ({rcCur})</th>
                    </tr>
                  </thead>
                  <tbody>
                    {rep.flows.map((f) => (
                      <tr key={f.currency}>
                        <td style={{ ...cell, padding: "8px 16px", fontWeight: 550 }}>{f.currency}</td>
                        <td style={{ ...cellR, padding: "8px 16px" }}>
                          {val(f.income)}{f.income_rc && f.currency !== rcCur && <div style={{ fontSize: 11, color: "#9ca3af" }}>≈ {val(f.income_rc)}</div>}
                        </td>
                        <td style={{ ...cellR, padding: "8px 16px" }}>
                          {val(f.expense, true)}{f.expense_rc && f.currency !== rcCur && <div style={{ fontSize: 11, color: "#9ca3af" }}>≈ {val(f.expense_rc)}</div>}
                        </td>
                        <td style={{ ...cellR, padding: "8px 16px" }}>
                          {val(f.deposit)}{f.deposit_rc && f.currency !== rcCur && <div style={{ fontSize: 11, color: "#9ca3af" }}>≈ {val(f.deposit_rc)}</div>}
                        </td>
                        <td style={{ ...cellR, padding: "8px 16px" }}>
                          {val(f.loan, true)}{f.loan_rc && f.currency !== rcCur && <div style={{ fontSize: 11, color: "#9ca3af" }}>≈ {val(f.loan_rc)}</div>}
                        </td>
                        <td style={{ ...cellR, padding: "8px 16px" }}>{val(f.net_rc)}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}
              <div style={{ padding: "10px 16px", fontSize: 12, color: "#6b7280", background: "#f9fafb", borderTop: "1px solid #f3f4f6" }}
                   onMouseEnter={() => setShowOps(true)}
                   onMouseMove={(e) => setTip({ x: e.clientX, y: e.clientY })}
                   onMouseLeave={() => { setShowOps(false); setTip(null); }}>
                Операций: {rep.ops_count}{rep.ops_excluded > 0 ? `, без курса исключено: ${rep.ops_excluded}` : ""}. Наведите — покажем детализацию.
              </div>
              {showOps && rep.movements.length > 0 && (
                <div
                  onMouseMove={(e) => setTip({ x: e.clientX, y: e.clientY })}
                  style={{
                    position: "fixed",
                    left: Math.min((tip?.x ?? hoverRef.current?.getBoundingClientRect().right ?? 480) + 16, window.innerWidth - 500),
                    top: Math.min((tip?.y ?? 320) + 16, window.innerHeight - 420),
                    zIndex: 50, width: 460, maxHeight: 400, overflowY: "auto",
                    background: "#ffffff", color: "#111827", border: "1px solid #d8dee9",
                    borderRadius: 10, boxShadow: "0 12px 32px rgba(0,0,0,.14)",
                    padding: "10px 14px", fontSize: 13,
                  }}
                >
                  <div style={{ fontWeight: 700, marginBottom: 6, fontSize: 13 }}>Движения за период ({rep.movements.length})</div>
                  {rep.movements.map((o, i) => (
                    <div key={i} style={{ padding: "5px 0", borderTop: i > 0 ? "1px solid #f3f4f6" : undefined, display: "flex", gap: 8, alignItems: "baseline", flexWrap: "wrap" }}>
                      <span style={{ color: "#9ca3af", fontVariantNumeric: "tabular-nums" }}>{o.date}</span>
                      <span style={{ ...KIND_STYLE[o.kind], padding: "1px 7px", borderRadius: 99, fontSize: 11, fontWeight: 600 }}>
                        {KIND_LABEL[o.kind] ?? o.kind}
                      </span>
                      <span style={{ fontVariantNumeric: "tabular-nums", fontWeight: 600 }}><Amt a={o.amount} hide={hide} neg={o.kind === "expense" || o.kind === "loan" ? true : undefined} /> {o.currency}</span>
                      {o.label && <span style={{ color: "#6b7280" }}>{o.label}</span>}
                      {o.comment && <span style={{ color: "#9ca3af", fontSize: 12 }}>{o.comment}</span>}
                    </div>
                  ))}
                </div>
              )}
            </div>
          </div>

          <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 24, marginBottom: 24, alignItems: "start" }}>
            {/* 2. Эффект переоценки */}
            <div style={card}>
              <div style={cardHead}>2. Эффект переоценки (в {rcCur})</div>
              <div style={pad}>
                <table style={{ width: "100%", borderCollapse: "collapse", fontSize: 13 }}>
                  <tbody>
                    {showWith && <tr><td style={{ padding: "8px 0" }}>С переоценкой</td><td style={{ textAlign: "right", padding: "8px 0" }}>{val(rep.delta_with_reval)}</td></tr>}
                    {showNo && <tr><td style={{ padding: "8px 0" }}>Без переоценки</td><td style={{ textAlign: "right", padding: "8px 0" }}>{val(rep.delta_no_reval)}</td></tr>}
                    <tr><td style={{ padding: "8px 0", fontWeight: 600 }}>Эффект переоценки</td><td style={{ textAlign: "right", padding: "8px 0", fontWeight: 600 }}>{val(rep.reval_effect)}</td></tr>
                  </tbody>
                </table>
                {rep.reval_rows.length > 0 && (
                  <table style={{ width: "100%", borderCollapse: "collapse", fontSize: 13, marginTop: 10, borderTop: "1px solid #f3f4f6" }}>
                    <thead>
                      <tr style={{ color: "#6b7280" }}>
                        <th style={{ ...cell, padding: "8px 8px 8px 0" }}>Валюта</th>
                        <th style={{ ...cellR, padding: "8px 8px 8px 0" }}>Остаток</th>
                        <th style={{ ...cellR, padding: "8px 8px 8px 0" }} title="Курс НБРК в тенге за 1 единицу на начало → конец периода">Курс НБРК → </th>
                        <th style={{ ...cellR, padding: "8px 8px 8px 0" }}>Δ курса</th>
                        <th style={{ ...cellR, padding: "8px 0" }}>Переоценка</th>
                      </tr>
                    </thead>
                    <tbody>
                      {rep.reval_rows.map((r) => (
                        <tr key={r.currency}>
                          <td style={{ ...cell, padding: "8px 8px 8px 0", fontWeight: 550 }}>
                            {r.currency}
                            <div style={{ fontSize: 10, color: "#9ca3af", fontWeight: 400 }}>{r.rate_pair}</div>
                          </td>
                          <td style={{ ...cellR, padding: "8px 8px 8px 0" }}>{val(r.bal_start)}</td>
                          <td style={{ ...cellR, padding: "8px 8px 8px 0", color: "#6b7280" }}>
                            {r.rate_start ?? "—"} → {r.rate_end ?? "—"}
                          </td>
                          <td style={{ ...cellR, padding: "8px 8px 8px 0", color: r.rate_delta?.startsWith("+") ? "#16a34a" : r.rate_delta?.startsWith("−") ? "#dc2626" : "#6b7280" }}>{r.rate_delta ?? "—"}</td>
                          <td style={{ ...cellR, padding: "8px 0" }}>{val(r.effect)}</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                )}
                <div style={{ fontSize: 11, color: "#9ca3af", marginTop: 8 }}>Курсы — НБРК в тенге за 1 единицу, как заданы; для строк KZT — курс {rcCur}/KZT (растёт рубль — тенге в рублях дешевеет). Эффект пересчёта — в {rcCur}, на границы периода.</div>
              </div>
            </div>

            {/* 4. Не отмечено */}
            <div style={card}>
              <div style={cardHead}>4. Неразмеченная разница</div>
              <div style={{ ...pad, display: "flex", gap: 24 }}>
                {showWith && (
                  <div>
                    <div style={{ ...kpiValue, fontSize: 20 }}>{val(rep.unmarked_with_reval)}</div>
                    <div style={{ fontSize: 11, color: "#6b7280", marginTop: 4 }}>с переоценкой</div>
                  </div>
                )}
                {showNo && (
                  <div>
                    <div style={{ ...kpiValue, fontSize: 20 }}>{val(rep.unmarked_no_reval)}</div>
                    <div style={{ fontSize: 11, color: "#6b7280", marginTop: 4 }}>без переоценки</div>
                  </div>
                )}
              </div>
              <p style={{ ...pad, margin: 0, fontSize: 12, color: "#6b7280", lineHeight: 1.4 }}>
                Разница между фактическим изменением баланса и объясняющими его движениями: операциями, начислениями по депозитам и кредитами. Дата начисления по вкладу прошла — деньги зачислены (выплата видна на балансе, капитализация — растит счёт вклада). Платёж по кредиту и частичное погашение — отток: они тоже вычитаются из разницы.
              </p>
            </div>
          </div>

          {rep.rates.length > 0 && (
            <div style={{ background: "#f9fafb", border: "1px solid #e5e7eb", borderRadius: 8, padding: "12px 16px", fontSize: 13, color: "#4b5563", display: "flex", flexWrap: "wrap", gap: 12, alignItems: "center" }}>
              <span style={{ fontWeight: 600 }}>Курсы НБРК:</span>
              {rep.rates.map((r, i) => (
                <span key={i} style={{ background: "#fff", border: "1px solid #d1d5db", padding: "2px 8px", borderRadius: 4, fontSize: 12 }}>
                  {r.currency}: <b>{r.rate}</b> ({r.kind}, на {r.source_date})
                </span>
              ))}
            </div>
          )}
        </>
      )}
    </div>
  );
}

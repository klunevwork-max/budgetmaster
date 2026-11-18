import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { DateText, today } from "./ui.tsx";

type CurrencyRow = { currency: string; start: string; end: string; delta: string };
type RevalRow = { currency: string; bal_start: string; rate_start: string | null; rate_end: string | null; rate_delta: string | null; effect: string | null };
type Movement = { date: string; kind: string; currency: string; amount: string; label: string | null; comment: string | null };
type FlowRow = { currency: string; income: string; expense: string; deposit: string; income_rc: string | null; expense_rc: string | null; deposit_rc: string | null; net_rc: string | null };
type RateRow = { kind: string; currency: string; rate: string; source_date: string; source: string; gap_days: number };
type Report = {
  start_date: string; end_date: string; auto_start: boolean; report_currency: string;
  currencies: CurrencyRow[];
  delta_with_reval: string | null; delta_no_reval: string | null; reval_effect: string | null;
  reval_rows: RevalRow[];
  flows: FlowRow[];
  income_total: string | null; expense_total: string | null; deposit_total: string | null; net_total: string | null;
  movements: Movement[];
  ops_count: number; ops_excluded: number;
  unmarked_with_reval: string | null; unmarked_no_reval: string | null;
  rates: RateRow[]; warnings: string[]
};

const th = { textAlign: "left" as const, padding: "4px 10px 4px 0", fontSize: 11, textTransform: "uppercase" as const, color: "#7d8aa0", fontWeight: 600, letterSpacing: ".4px" };
const td = { padding: "5px 10px 5px 0", fontSize: 13, color: "#1c2430" };
const tdN = { ...td, fontVariantNumeric: "tabular-nums" };
const bar = { display: "flex", gap: 10, alignItems: "center", flexWrap: "wrap" as const, marginBottom: 16 };
const input = { padding: "6px 8px", border: "1px solid #cfd6e0", borderRadius: 6, fontSize: 13, color: "#1c2430", background: "#fff" };
const btn = { border: "1px solid #cfd6e0", background: "#fff", color: "#1c2430", borderRadius: 6, padding: "6px 10px", cursor: "pointer", fontSize: 13 };
const card = { background: "#fff", border: "1px solid #e5e7eb", borderRadius: 10, padding: 16, marginBottom: 16 };

const KIND_LABEL: Record<string, string> = { income: "доход", expense: "расход", deposit: "депозит" };
const KIND_COLOR: Record<string, string> = { income: "#2c7a43", expense: "#b0403a", deposit: "#2f6feb" };
const RC_LABELS: Record<string, string> = { KZT: "₸ тенге", USD: "$ доллар", EUR: "€ евро", RUB: "₽ рубль" };

export default function ReportNewTab({ hide }: { hide: boolean }) {
  const [end, setEnd] = useState(today());
  const [start, setStart] = useState("");
  const [rc, setRc] = useState("KZT");
  const [noTax, setNoTax] = useState(false);
  const [noRes, setNoRes] = useState(false);
  const [rep, setRep] = useState<Report | null>(null);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  const [showOps, setShowOps] = useState(false);
  const [tip, setTip] = useState<{ x: number; y: number } | null>(null);
  const hoverRef = useRef<HTMLDivElement | null>(null);

  const load = useCallback(async () => {
    setBusy(true); setErr("");
    try {
      setRep(await invoke<Report>("build_report", {
        end, start: start.trim() || null, currency: rc,
        excludeTaxes: noTax, excludeReserves: noRes
      }));
    } catch (e) { setErr(String(e)); setRep(null); }
    finally { setBusy(false); }
  }, [end, start, rc, noTax, noRes]);

  useEffect(() => { load().catch((e) => setErr(String(e))); }, [load]);
  useEffect(() => {
    let alive = true;
    const stop = () => { if (alive) load().catch((e) => setErr(String(e))); };
    let t: number | undefined;
    const un = listen("rates-updated", () => { clearTimeout(t); t = window.setTimeout(stop, 500); });
    return () => { alive = false; clearTimeout(t); un.then((f) => f()); };
  }, [load]);

  const signCls = (s: string | null) => (s && s.trim().startsWith("-") ? "neg" : "");
  // «Скрыть суммы»: маскируем денежные значения, курсы и даты остаются видны
  const m = (s: string | null): string => (s === null ? "н/д" : hide ? "•••" : s);
  const rcCur = rep?.report_currency ?? rc;

  return (
    <div>
      <style>{`.rep-card{position:relative}.rep-card:hover{box-shadow:0 2px 10px rgba(20,30,50,.07)}.rep-sum{border-color:#d8e2f2}.rep-sum-l{font-size:11px;text-transform:uppercase;letter-spacing:.4px;color:#7d8aa0;font-weight:600}.rep-sum-v{font-size:22px;font-variant-numeric:tabular-nums;margin-top:4px;color:#1c2430}.rep-sum-hint{font-size:12px;color:#94a0b0;margin-top:4px}.pos{color:#2c7a43}.neg{color:#b00}`}</style>
      <div style={bar}>
        <label>Дата отчёта< DateText value={end} onChange={setEnd} /></label>
        <label>Начало (пусто = авто)<DateText value={start} onChange={setStart} /></label>
        <label>Валюта отчёта
          <select value={rc} onChange={(e) => setRc(e.target.value)} style={input}>
            {Object.entries(RC_LABELS).map(([c, l]) => <option key={c} value={c}>{l}</option>)}
          </select>
        </label>
        <label style={{ display: "flex", gap: 6, alignItems: "center", fontSize: 13 }}>
          <input type="checkbox" checked={noTax} onChange={(e) => setNoTax(e.target.checked)} />
          исключить налоги
        </label>
        <label style={{ display: "flex", gap: 6, alignItems: "center", fontSize: 13 }}>
          <input type="checkbox" checked={noRes} onChange={(e) => setNoRes(e.target.checked)} />
          исключить валютные резервы (USD/EUR)
        </label>
        <button style={btn} onClick={() => load()} disabled={busy}>{busy ? "Пересчёт…" : "Пересчитать"}</button>
      </div>
      {err && <p style={{ color: "#b00" }}>{err}</p>}
      {rep && (
        <>
          <p style={{ fontSize: 13 }}>
            Период: <b>{rep.start_date}{rep.auto_start ? " (авто — предыдущая фиксация)" : ""}</b> → <b>{rep.end_date}</b>
          </p>
          {rep.warnings.length > 0 && (
            <ul style={{ color: "#8a5a00", fontSize: 13 }}>
              {rep.warnings.map((w, i) => <li key={i}>{w}</li>)}
            </ul>
          )}

          {/* Сводка */}
          <div style={{ display: "grid", gridTemplateColumns: "repeat(4, minmax(180px, 1fr))", gap: 12, marginBottom: 16 }}>
            <div style={{ background: "#fff", border: "1px solid #d8e2f2", borderRadius: 10, padding: 16 }}>
              <div className="rep-sum-l">Изменение баланса</div>
              <div className={`rep-sum-v ${signCls(rep.delta_with_reval)}`}>{m(rep.delta_with_reval)}</div>
              <div className="rep-sum-hint">{rcCur}, курсы периода</div>
            </div>
            <div style={{ background: "#fff", border: "1px solid #d8e2f2", borderRadius: 10, padding: 16 }}>
              <div className="rep-sum-l">…без переоценки</div>
              <div className={`rep-sum-v ${signCls(rep.delta_no_reval)}`}>{m(rep.delta_no_reval)}</div>
              <div className="rep-sum-hint">по курсу конца периода</div>
            </div>
            <div style={{ background: "#fff", border: "1px solid #d8e2f2", borderRadius: 10, padding: 16 }}>
              <div className="rep-sum-l">Эффект переоценки валюты</div>
              <div className={`rep-sum-v ${signCls(rep.reval_effect)}`}>{m(rep.reval_effect)}</div>
              <div className="rep-sum-hint">разница двух строк выше</div>
            </div>
            <div style={{ background: "#fff", border: "1px solid #d8e2f2", borderRadius: 10, padding: 16 }}>
              <div className="rep-sum-l">Не отмечено</div>
              <div className={`rep-sum-v ${signCls(rep.unmarked_with_reval)}`}>{m(rep.unmarked_with_reval)}</div>
              <div className="rep-sum-hint">баланс не объяснён расходами</div>
            </div>
          </div>

          {/* 1. Движение по валютам */}
          <div style={card}>
            <h3 style={{ marginTop: 0 }}>1. Движение по валютам</h3>
            <p style={{ fontSize: 13, color: "#94a0b0" }}>Остатки в родных валютах; итоговые суммы — в {rcCur}.</p>
            <table style={{ borderCollapse: "collapse" }}>
              <thead><tr><th style={th}>Валюта</th><th style={th}>Начало</th><th style={th}>Конец</th><th style={th}>Δ</th></tr></thead>
              <tbody>
                {rep.currencies.length === 0 && <tr><td style={td} colSpan={4}>нет валют с ненулевыми остатками</td></tr>}
                {rep.currencies.map((l) => (
                  <tr key={l.currency}>
                    <td style={td}><b>{l.currency}</b></td>
                    <td style={tdN}>{m(l.start)}</td>
                    <td style={tdN}>{m(l.end)}</td>
                    <td style={tdN}>{m(l.delta)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>

          {/* 2. Переоценка */}
          <div style={card}>
            <h3 style={{ marginTop: 0 }}>2. За счёт чего изменился баланс</h3>
            <p style={{ fontSize: 13, color: "#94a0b0" }}>
              Валюты переоценены с курса начала периода к курсу конца; курсы показаны в {rcCur} за 1 единицу валюты.
              Остатки валют, заведённых внутри периода, считаются по курсу конца периода.
            </p>
            <table style={{ borderCollapse: "collapse" }}>
              <thead>
                <tr><th style={th}>Валюта</th><th style={th}>Остаток на начало</th><th style={th}>Курс начала ({rcCur})</th><th style={th}>Курс конца ({rcCur})</th><th style={th}>Δ курса</th><th style={th}>Переоценка ({rcCur})</th></tr>
              </thead>
              <tbody>
                {rep.reval_rows.length === 0 && <tr><td style={td} colSpan={6}>нет валют с остатком на начало периода — переоценка нулевая</td></tr>}
                {rep.reval_rows.map((r) => (
                  <tr key={r.currency}>
                    <td style={td}><b>{r.currency}</b></td>
                    <td style={tdN}>{m(r.bal_start)}</td>
                    <td style={tdN}>{r.rate_start ?? "н/д"}</td>
                    <td style={tdN}>{r.rate_end ?? "н/д"}</td>
                    <td style={tdN}>{r.rate_delta ?? "—"}</td>
                    <td style={tdN}>{m(r.effect)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
            {rep.rates.length > 0 && (
              <div style={{ marginTop: 10 }}>
                <div style={{ fontSize: 11, textTransform: "uppercase", color: "#7d8aa0", fontWeight: 600 }}>Курсы НБРК (к тенге), использованные при пересчёте</div>
                <table style={{ borderCollapse: "collapse", marginTop: 6 }}>
                  <thead><tr><th style={th}>Дата</th><th style={th}>Валюта</th><th style={th}>Курс</th><th style={th}>Источник</th><th style={th}>Свежесть</th></tr></thead>
                  <tbody>
                    {rep.rates.map((r, i) => (
                      <tr key={i}>
                        <td style={tdN}>{r.kind === "начало" ? rep.start_date : rep.end_date}</td>
                        <td style={td}>{r.currency}</td>
                        <td style={tdN}>{r.rate}</td>
                        <td style={td}>{r.source_date}{r.source === "nbrk_prev" ? " (пред. день)" : ""}</td>
                        <td style={td}>{r.gap_days > 0 ? `${r.gap_days} дн.` : "в день"}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </div>

          {/* 3. Операции и депозиты за период (родная валюта + пересчёт в валюту отчёта) */}
          <div style={{ ...card, position: "relative" }}
               onMouseEnter={() => setShowOps(true)}
               onMouseLeave={() => { setShowOps(false); setTip(null); }}>
            <h3 style={{ marginTop: 0 }}>3. Операции и депозиты за период</h3>
            <p style={{ fontSize: 13, color: "#94a0b0" }}>
              {rep.ops_count} проводок и начислений. Суммы — в родной валюте, справа — пересчёт в {rcCur}. Наведите на блок — покажем детализацию.
              {rep.ops_excluded > 0 && <> {rep.ops_excluded} проводок исключены из-за отсутствия курсов.</>}
            </p>
            <table style={{ borderCollapse: "collapse" }}>
              <thead>
                <tr>
                  <th style={th}>Валюта</th>
                  <th style={th}>Доход</th><th style={th}>≈ {rcCur}</th>
                  <th style={th}>Расход</th><th style={th}>≈ {rcCur}</th>
                  <th style={th}>Депозиты</th><th style={th}>≈ {rcCur}</th>
                  <th style={th}>Итог ({rcCur})</th>
                </tr>
              </thead>
              <tbody>
                {rep.flows.length === 0 && <tr><td style={td} colSpan={8}>за период не было движений</td></tr>}
                {rep.flows.map((f) => (
                  <tr key={f.currency}>
                    <td style={td}><b>{f.currency}</b></td>
                    <td style={tdN}>{m(f.income)}</td>
                    <td style={tdN}>{m(f.income_rc)}</td>
                    <td style={tdN}>{m(f.expense)}</td>
                    <td style={tdN}>{m(f.expense_rc)}</td>
                    <td style={tdN}>{m(f.deposit)}</td>
                    <td style={tdN}>{m(f.deposit_rc)}</td>
                    <td style={tdN}>{m(f.net_rc)}</td>
                  </tr>
                ))}
              </tbody>
              <tfoot>
                <tr>
                  <td style={{ ...td, fontWeight: 700 }}>Итого ({rcCur})</td>
                  <td style={{ ...tdN, fontWeight: 700 }} colSpan={3}>{m(rep.income_total)}</td>
                  <td style={{ ...tdN, fontWeight: 700 }}>{m(rep.expense_total)}</td>
                  <td style={{ ...tdN, fontWeight: 700 }} colSpan={2}>{m(rep.deposit_total)}</td>
                  <td style={{ ...tdN, fontWeight: 700 }} className={signCls(rep.net_total)}>{m(rep.net_total)}</td>
                </tr>
              </tfoot>
            </table>
            <div style={{ fontSize: 12, color: "#94a0b0", marginTop: 8 }}>Чистая прибыль: доход − расход; начисления по депозитам показаны отдельной колонкой.</div>
            {showOps && rep.movements.length > 0 && (
              <div
                ref={hoverRef}
                onMouseMove={(e) => setTip({ x: e.clientX, y: e.clientY })}
                style={{
                  position: "fixed",
                  left: Math.min((tip?.x ?? 480) + 18, window.innerWidth - 500),
                  top: Math.min((tip?.y ?? 320) + 18, window.innerHeight - 420),
                  zIndex: 50, maxWidth: 480, maxHeight: 400, overflowY: "auto",
                  background: "#ffffff", color: "#1c2430", border: "1px solid #c9d4e5",
                  borderRadius: 10, boxShadow: "0 12px 40px rgba(20,30,50,.18)",
                  padding: 12, fontSize: 13
                }}
              >
                <div style={{ fontWeight: 700, marginBottom: 6 }}>Движения за период ({rep.movements.length})</div>
                {rep.movements.map((o, i) => (
                  <div key={i} style={{ padding: "4px 0", borderTop: i > 0 ? "1px solid #f3f5f8" : undefined }}>
                    <span style={{ color: "#7d8aa0", marginRight: 8 }}>{o.date}</span>
                    <span style={{ color: KIND_COLOR[o.kind] ?? "#1c2430", fontWeight: 600, marginRight: 8 }}>
                      {KIND_LABEL[o.kind] ?? o.kind}
                    </span>
                    <span style={{ fontVariantNumeric: "tabular-nums" }}>{hide ? "•••" : o.amount} {o.currency}</span>
                    <span style={{ color: "#7d8aa0" }}> · {o.label ?? "без категории"}</span>
                    {o.comment && <div style={{ fontSize: 12, color: "#94a0b0" }}>{o.comment}</div>}
                  </div>
                ))}
              </div>
            )}
          </div>

          {/* 4. Не отмечено */}
          <div style={card}>
            <h3 style={{ marginTop: 0 }}>4. Не отмечено</h3>
            <p style={{ fontSize: 13, color: "#94a0b0" }}>Разница между фактическим изменением баланса и расходами/доходами из блока 3 (без депозитов — они не прошли через балансы).</p>
            <table style={{ borderCollapse: "collapse" }}>
              <tbody>
                <tr><td style={td}>Не отмечено с переоценкой</td><td style={tdN}><b>{m(rep.unmarked_with_reval)}</b></td></tr>
                <tr><td style={td}>Не отмечено без переоценки</td><td style={tdN}><b>{m(rep.unmarked_no_reval)}</b></td></tr>
              </tbody>
            </table>
          </div>
        </>
      )}
    </div>
  );
}

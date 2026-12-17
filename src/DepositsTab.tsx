import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { AmountInput, DateText, DeleteButton, formatInput, formatPct, formatRateInput, parseRateBps, today, whole } from "./ui";

type Deposit = {
  id: number; name: string; currency: string;
  principal_minor: number; principal: string;
  rate_bp: number; start_date: string; term_months: number;
  accrual_months: number; capitalize: boolean; payout_first: boolean; end_date: string;
};
type DepositState = {
  deposit_id: number;
  balance_minor: number; balance: string;
  accrued_minor: number; accrued: string;
  expected_interest_minor: number; expected_interest: string;
  topped_up_minor: number; topped_up: string;
  next_accrual_date: string; end_date: string; closed: boolean;
};
type Topup = { id: number; deposit_id: number; date: string; amount_minor: number; amount: string };
type AccrualRow = {
  no: number; date: string; days: number;
  topup_minor: number; topup: string;
  interest_minor: number; interest: string;
  credited_minor: number; credited: string;
  payout_minor: number; payout: string;
  balance_after_minor: number; balance_after: string;
  status: "paid" | "plan";
};

const CURRENCIES = ["KZT", "USD", "EUR", "RUB"];

const input = { padding: "6px 10px", borderRadius: 6, border: "1px solid #4b5563", background: "#1f2937", color: "#f3f4f6", fontSize: 14 };
const label = { fontSize: 12, color: "#9ca3af", display: "flex", flexDirection: "column" as const, gap: 4 };
const btnPrimary = { padding: "6px 14px", borderRadius: 6, border: "none", background: "#2563eb", color: "#fff", cursor: "pointer", fontSize: 14 };
const btnSecondary = { padding: "6px 14px", borderRadius: 6, border: "1px solid #4b5563", background: "#1f2937", color: "#e5e7eb", cursor: "pointer", fontSize: 14 };
const tileTitle = { fontSize: "12px", color: "#9ca3af", marginBottom: 4 };
const tileValue = { fontSize: "16px", fontWeight: "bold" as const };

/** минорные единицы -> целая валюта с разделителями */
function w(minor: number): string {
  return Math.round(minor / 100).toLocaleString("ru-RU");
}

export function DepositsTab() {
  const [deposits, setDeposits] = useState<Deposit[]>([]);
  const [states, setStates] = useState<Record<number, DepositState>>({});
  const [topups, setTopups] = useState<Record<number, Topup[]>>({});
  const [msg, setMsg] = useState("");

  // форма нового вклада
  const [adding, setAdding] = useState(false);
  const [fName, setFName] = useState("");
  const [fCur, setFCur] = useState("KZT");
  const [fAmount, setFAmount] = useState("");
  const [fRate, setFRate] = useState("");
  const [fStart, setFStart] = useState(today());
  const [fTerm, setFTerm] = useState("12");
  const [fAccrual, setFAccrual] = useState("1");
  const [fCap, setFCap] = useState("capitalize");
  const [fFirst, setFFirst] = useState(false); // выплата процентов 1-го числа (только для ежемесячного начисления)

  const [editId, setEditId] = useState<number | null>(null);

  // форма пополнения
  const [topupId, setTopupId] = useState<number | null>(null);
  const [tDate, setTDate] = useState(today());
  const [tAmount, setTAmount] = useState("");

  // график начислений
  const [schedDep, setSchedDep] = useState<Deposit | null>(null);
  const [schedRows, setSchedRows] = useState<AccrualRow[]>([]);
  const [schedErr, setSchedErr] = useState("");

  const loadSchedule = useCallback(async (depId: number) => {
    try {
      setSchedRows(await invoke<AccrualRow[]>("deposit_schedule", { id: depId, asOf: today() }));
      setSchedErr("");
    } catch (e) { setSchedErr(String(e)); }
  }, []);

  function openSchedule(dep: Deposit) {
    setSchedDep(dep);
    setSchedRows([]);
    setSchedErr("");
    void loadSchedule(dep.id);
  }

  const load = useCallback(async () => {
    const ds = await invoke<Deposit[]>("list_deposits");
    setDeposits(ds);
    const ss = await invoke<DepositState[]>("deposit_states", { asOf: today() });
    const map: Record<number, DepositState> = {};
    for (const s of ss) map[s.deposit_id] = s;
    setStates(map);
    const ts: Record<number, Topup[]> = {};
    for (const d of ds) ts[d.id] = await invoke<Topup[]>("list_topups", { id: d.id });
    setTopups(ts);
  }, []);

  useEffect(() => { load().catch((e) => setMsg(String(e))); }, [load]);

  async function act(fn: () => Promise<unknown>) {
    setMsg("");
    try { await fn(); await load(); if (schedDep) void loadSchedule(schedDep.id); }
    catch (e) { setMsg(String(e)); }
  }

  function submitAdd() {
    void act(async () => {
      const args = {
        name: fName,
        currency: fCur,
        amount: fAmount,
        rateBps: parseRateBps(fRate),
        startDate: fStart,
        termMonths: Number(fTerm),
        accrualMonths: Number(fAccrual),
        capitalize: fCap === "capitalize",
        payoutFirst: fAccrual === "1" && fFirst,
      };
      if (editId === null) await invoke("add_deposit", args);
      else await invoke("update_deposit", { id: editId, ...args });
      closeForm();
    });
  }

  function startEdit(dep: Deposit) {
    setEditId(dep.id); setAdding(true); setMsg("");
    setFName(dep.name); setFCur(dep.currency);
    setFAmount(formatInput(whole(dep.principal)));
    setFRate(formatPct(dep.rate_bp));
    setFStart(dep.start_date); setFTerm(String(dep.term_months));
    setFAccrual(String(dep.accrual_months)); setFCap(dep.capitalize ? "capitalize" : "payout");
    setFFirst(dep.payout_first);
  }

  function closeForm() {
    setAdding(false); setEditId(null);
    setFName(""); setFAmount(""); setFRate("");
    setFAccrual("1"); setFCap("capitalize"); setFFirst(false);
  }

  function submitTopup(depId: number) {
    void act(async () => {
      await invoke("add_topup", { id: depId, date: tDate, amount: tAmount });
      setTopupId(null);
      setTAmount("");
    });
  }

  return (
    <div style={{ padding: "24px", color: "#e5e7eb" }}>
      <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", marginBottom: "20px" }}>
        <h2 style={{ fontSize: "24px", fontWeight: "bold", margin: 0 }}>💼 Депозиты</h2>
        <button style={btnPrimary} onClick={() => { setAdding(!adding); setEditId(null); setMsg(""); }}>{adding ? "Отмена" : "Добавить вклад"}</button>
      </div>

      {msg && <p style={{ color: "#f87171", fontSize: 13 }}>{msg}</p>}

      {adding && (
        <div style={{ background: "#111827", border: "1px solid #374151", borderRadius: 12, padding: 20, marginBottom: 20 }}>
          <h3 style={{ margin: "0 0 12px 0", fontSize: 16 }}>{editId === null ? "Новый вклад" : "Изменение вклада"}</h3>
          <div style={{ display: "grid", gridTemplateColumns: "repeat(auto-fit, minmax(150px, 1fr))", gap: 12, alignItems: "end" }}>
            <label style={label}>Название<input style={input} placeholder="Вклад в банке" value={fName} onChange={(e) => setFName(e.target.value)} /></label>
            <label style={label}>Валюта
              <select style={input} value={fCur} onChange={(e) => setFCur(e.target.value)}>
                {CURRENCIES.map((c) => <option key={c}>{c}</option>)}
              </select>
            </label>
            <label style={label}>Сумма
              <AmountInput value={fAmount} onChange={setFAmount} placeholder="1 000 000" />
            </label>
            <label style={label}>Ставка, %
              <input style={{ ...input, width: 80 }} inputMode="decimal" placeholder="14,5" value={fRate} onChange={(e) => setFRate(formatRateInput(e.target.value))} />
            </label>
            <label style={label}>Дата открытия
              <DateText value={fStart} onChange={setFStart} style={input} />
            </label>
            <label style={label}>Срок, мес.
              <input style={{ ...input, width: 70 }} inputMode="numeric" value={fTerm} onChange={(e) => setFTerm(e.target.value.replace(/\D/g, ""))} />
            </label>
            <label style={label}>Начисление, мес.
              <select style={input} value={fAccrual} onChange={(e) => setFAccrual(e.target.value)}>
                <option value="1">каждый месяц</option>
                <option value="3">каждые 3 месяца</option>
                <option value="6">каждые 6 месяцев</option>
                <option value="12">раз в год</option>
                <option value="0">в конце срока</option>
              </select>
            </label>
            <label style={label}>Проценты
              <select style={input} value={fCap} onChange={(e) => setFCap(e.target.value)}>
                <option value="capitalize">Капитализация (в тело)</option>
                <option value="payout">Выплата на руки</option>
              </select>
            </label>
            {fAccrual === "1" && (
              <label style={{ ...label, flexDirection: "row" as const, alignItems: "center", gap: 8 }}>
                <input type="checkbox" style={{ width: 16, height: 16 }} checked={fFirst} onChange={(e) => setFFirst(e.target.checked)} />
                <span>Выплата 1-го числа<br /><span style={{ fontSize: 11, color: "#6b7280" }}>периоды режутся до 1-го числа, как на вкладе кошелька</span></span>
              </label>
            )}
            <button style={btnPrimary} onClick={submitAdd}>Сохранить</button>
          </div>
          <p style={{ margin: "10px 0 0 0", fontSize: 12, color: "#6b7280" }}>
            Проценты простые по фактическим дням (база 365). Пополнения начинают приносить проценты со своей даты.
            «В конце срока» — одно начисление на дату окончания вклада.
          </p>
        </div>
      )}

      {deposits.length === 0 && !adding && (
        <p style={{ color: "#9ca3af" }}>Вкладов пока нет. Нажмите «Добавить вклад».</p>
      )}

      <div style={{ display: "grid", gap: "20px" }}>
        {deposits.map((dep) => {
          const st = states[dep.id];
          const ratePercent = formatPct(dep.rate_bp);
          const accrualLabel: Record<number, string> = { 0: "в конце срока", 1: "ежемесячно", 3: "раз в квартал", 6: "раз в полгода", 12: "раз в год" };
          const ts = topups[dep.id] ?? [];
          return (
            <div key={dep.id} style={{ background: "#111827", border: "1px solid #374151", borderRadius: "12px", padding: "20px" }}>
              <div style={{ display: "flex", justifyContent: "space-between", alignItems: "flex-start", marginBottom: "16px" }}>
                <div>
                  <h3 style={{ fontSize: "18px", fontWeight: "bold", color: "#f3f4f6", margin: "0 0 4px 0" }}>{dep.name}</h3>
                  <span style={{ fontSize: 13, color: "#9ca3af" }}>
                    Открыт: {dep.start_date} • До: {dep.end_date} • Срок: {dep.term_months} мес. • Ставка: {ratePercent}% • Начисление: {accrualLabel[dep.accrual_months] ?? `${dep.accrual_months} мес.`}{dep.payout_first && dep.accrual_months === 1 ? " (1-го числа)" : ""} • {dep.capitalize ? "капитализация" : "выплата"}
                  </span>
                </div>
                <div style={{ display: "flex", gap: 8, alignItems: "center" }}>
                  <span style={{ background: "#1f2937", padding: "6px 12px", borderRadius: 6, fontSize: 14, color: "#60a5fa" }}>{dep.currency}</span>
                  <button style={btnSecondary} onClick={() => openSchedule(dep)}>График</button>
                  {ts.length === 0 && (
                    <button style={btnSecondary} title="Параметры можно менять, пока нет пополнений" onClick={() => startEdit(dep)}>Изменить</button>
                  )}
                  {st && !st.closed && (
                    <button style={btnSecondary} onClick={() => { setTopupId(topupId === dep.id ? null : dep.id); setTAmount(""); }}>Пополнить</button>
                  )}
                  <DeleteButton text="Удалить" onConfirm={() => { void act(() => invoke("delete_deposit", { id: dep.id })); }} />
                </div>
              </div>

              {st && st.closed && (
                <p style={{ margin: "0 0 12px 0", fontSize: 13, color: "#34d399" }}>
                  ✔ Срок вклада истёк {dep.end_date} — возвращено {w(ts.reduce((s, t) => s + t.amount_minor, dep.principal_minor))} {dep.currency}
                  {st.accrued_minor > 0 ? <> , заработано процентов {whole(st.accrued)}</> : null}.
                </p>
              )}

              <div style={{ display: "grid", gridTemplateColumns: "repeat(4, 1fr)", gap: "16px", background: "#1f2937", padding: "16px", borderRadius: "8px" }}>
                <div>
                  <div style={tileTitle}>Сумма на сегодня</div>
                  <div style={{ ...tileValue, color: st?.closed ? "#6b7280" : "#f3f4f6" }}>{st ? (st.closed ? "закрыт" : whole(st.balance)) : "—"}</div>
                  {st && st.topped_up_minor > 0 && !st.closed && (
                    <div style={{ fontSize: 11, color: "#6b7280", marginTop: 2 }}>пополнения: {whole(st.topped_up)}</div>
                  )}
                </div>
                <div>
                  <div style={tileTitle}>Проценты заработаны</div>
                  <div style={{ ...tileValue, color: "#34d399" }}>{st ? whole(st.accrued) : "—"}</div>
                  {st && !st.closed && st.next_accrual_date && (
                    <div style={{ fontSize: 11, color: "#6b7280", marginTop: 2 }}>следующее: {st.next_accrual_date}</div>
                  )}
                </div>
                <div>
                  <div style={tileTitle}>Доход за весь срок</div>
                  <div style={{ ...tileValue, color: "#fbbf24" }}>{st ? whole(st.expected_interest) : "—"}</div>
                </div>
                <div>
                  <div style={tileTitle}>Окончание срока</div>
                  <div style={tileValue}>{dep.end_date}</div>
                </div>
              </div>

              {ts.length > 0 && (
                <div style={{ marginTop: 14 }}>
                  <div style={{ fontSize: 12, color: "#9ca3af", marginBottom: 6 }}>Пополнения (можно отменить — график пересчитается)</div>
                  {ts.map((t) => (
                    <div key={t.id} style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 10, padding: "6px 10px", background: "#0b1220", border: "1px solid #1f2937", borderRadius: 6, marginBottom: 6, fontSize: 13 }}>
                      <span style={{ color: "#d1d5db" }}>{t.date} — +{whole(t.amount)} {dep.currency}</span>
                      <DeleteButton text="Удалить" onConfirm={() => { void act(() => invoke("delete_topup", { id: t.id })); }} />
                    </div>
                  ))}
                </div>
              )}

              {topupId === dep.id && st && !st.closed && (
                <div style={{ marginTop: 16, background: "#0b1220", border: "1px solid #374151", borderRadius: 8, padding: 16 }}>
                  <div style={{ display: "flex", gap: 12, flexWrap: "wrap", alignItems: "end" }}>
                    <label style={label}>Дата пополнения
                      <DateText value={tDate} onChange={setTDate} style={input} />
                    </label>
                    <label style={label}>Сумма
                      <AmountInput value={tAmount} onChange={setTAmount} placeholder="200 000" />
                    </label>
                    <button style={btnPrimary} disabled={!tAmount} onClick={() => submitTopup(dep.id)}>Пополнить</button>
                    <button style={btnSecondary} onClick={() => setTopupId(null)}>Отмена</button>
                  </div>
                  <p style={{ margin: "10px 0 0 0", fontSize: 12, color: "#6b7280" }}>
                    Пополнение в пределах срока: {dep.start_date} … {dep.end_date}. Проценты по нему пойдут с даты пополнения.
                  </p>
                </div>
              )}
            </div>
          );
        })}
      </div>

      {schedDep && (
        <div
          onClick={() => setSchedDep(null)}
          style={{ position: "fixed", inset: 0, background: "rgba(0,0,0,0.6)", display: "flex", alignItems: "center", justifyContent: "center", zIndex: 100, padding: 24 }}
        >
          <div
            onClick={(e) => e.stopPropagation()}
            style={{ background: "#111827", border: "1px solid #374151", borderRadius: 12, maxWidth: 900, width: "100%", maxHeight: "80vh", display: "flex", flexDirection: "column" }}
          >
            <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", padding: "14px 20px", borderBottom: "1px solid #374151" }}>
              <div>
                <h3 style={{ margin: 0, fontSize: 16 }}>График начислений: {schedDep.name}</h3>
                <span style={{ fontSize: 12, color: "#9ca3af" }}>
                  {whole(schedDep.principal)} {schedDep.currency} • {formatPct(schedDep.rate_bp)}% • с {schedDep.start_date} по {schedDep.end_date} • {schedDep.capitalize ? "капитализация" : "выплата процентов"}
                </span>
              </div>
              <button onClick={() => setSchedDep(null)} style={{ background: "none", border: "none", color: "#9ca3af", fontSize: 18, cursor: "pointer" }}>✕</button>
            </div>
            <div style={{ overflow: "auto", padding: "0 8px 8px 8px" }}>
              {schedErr && <p style={{ color: "#f87171", fontSize: 13 }}>{schedErr}</p>}
              {!schedErr && schedRows.length === 0 && <p style={{ color: "#9ca3af" }}>Нет данных.</p>}
              {schedRows.length > 0 && (
                <table style={{ width: "100%", borderCollapse: "collapse", fontSize: 12 }}>
                  <thead>
                    <tr style={{ color: "#9ca3af", position: "sticky", top: 0, background: "#111827" }}>
                      <th style={{ padding: "8px 6px", textAlign: "left" }}>№</th>
                      <th style={{ padding: "8px 6px", textAlign: "left" }}>Период до</th>
                      <th style={{ padding: "8px 6px", textAlign: "right" }} title="Фактические дни">Дн.</th>
                      <th style={{ padding: "8px 6px", textAlign: "right" }}>Пополнение</th>
                      <th style={{ padding: "8px 6px", textAlign: "right" }}>Начислено</th>
                      <th style={{ padding: "8px 6px", textAlign: "right" }}>В тело</th>
                      <th style={{ padding: "8px 6px", textAlign: "right" }} title="Выплата процентов или возврат вклада в конце срока">Выплата</th>
                      <th style={{ padding: "8px 6px", textAlign: "right" }}>На вкладе</th>
                      <th style={{ padding: "8px 6px", textAlign: "left" }}></th>
                    </tr>
                  </thead>
                  <tbody>
                    {schedRows.map((r) => (
                      <tr key={r.no} style={{ borderBottom: "1px solid #1f2937", color: r.status === "paid" ? "#6b7280" : "#e5e7eb", background: r.topup_minor > 0 ? "#0b2417" : undefined }}>
                        <td style={{ padding: "6px" }}>{r.no}</td>
                        <td style={{ padding: "6px" }}>{r.date}</td>
                        <td style={{ padding: "6px", textAlign: "right", color: "#6b7280" }}>{r.days || ""}</td>
                        <td style={{ padding: "6px", textAlign: "right", color: "#fbbf24" }}>{r.topup_minor > 0 ? "+" + whole(r.topup) : ""}</td>
                        <td style={{ padding: "6px", textAlign: "right", color: "#34d399" }}>{whole(r.interest)}</td>
                        <td style={{ padding: "6px", textAlign: "right" }}>{r.credited_minor > 0 ? whole(r.credited) : ""}</td>
                        <td style={{ padding: "6px", textAlign: "right" }}>{r.payout_minor > 0 ? whole(r.payout) : ""}</td>
                        <td style={{ padding: "6px", textAlign: "right" }}>{whole(r.balance_after)}</td>
                        <td style={{ padding: "6px", fontSize: 11, whiteSpace: "nowrap" }}>{r.status === "paid" ? "✔ прошло" : "план"}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}
            </div>
            <div style={{ padding: "10px 20px", borderTop: "1px solid #374151", fontSize: 11, color: "#6b7280" }}>
              Последний ряд — возврат вклада в конце срока. Жёлтым в таблице подсвечены периоды с пополнениями; после отмены пополнения план пересчитывается.
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

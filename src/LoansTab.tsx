import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { AmountInput, DeleteButton, formatInput, today, whole } from "./ui";

type Loan = {
  id: number; name: string; currency: string;
  principal_minor: number; principal: string;
  rate_bp: number; start_date: string; term_months: number; kind: string;
};
type LoanState = {
  loan_id: number;
  monthly_payment_minor: number; monthly_payment: string;
  remaining_principal_minor: number; remaining_principal: string;
  interest_portion_minor: number; interest_portion: string;
  principal_portion_minor: number; principal_portion: string;
  paid_months: number; closed: boolean;
};
type ScheduleRow = {
  no: number; date: string;
  payment_minor: number; payment: string;
  interest_minor: number; interest: string;
  body_minor: number; body: string;
  balance_after_minor: number; balance_after: string;
  repayment_minor: number; repayment: string;
  status: "paid" | "plan";
};
type Repayment = { id: number; loan_id: number; date: string; amount_minor: number; amount: string; mode: string };

const CURRENCIES = ["KZT", "USD", "EUR", "RUB"];

const input = { padding: "6px 10px", borderRadius: 6, border: "1px solid #4b5563", background: "#1f2937", color: "#f3f4f6", fontSize: 14 };
const label = { fontSize: 12, color: "#9ca3af", display: "flex", flexDirection: "column" as const, gap: 4 };
const btnPrimary = { padding: "6px 14px", borderRadius: 6, border: "none", background: "#2563eb", color: "#fff", cursor: "pointer", fontSize: 14 };
const btnSecondary = { padding: "6px 14px", borderRadius: 6, border: "1px solid #4b5563", background: "#1f2937", color: "#e5e7eb", cursor: "pointer", fontSize: 14 };

export function LoansTab() {
  const [loans, setLoans] = useState<Loan[]>([]);
  const [states, setStates] = useState<Record<number, LoanState>>({});
  const [reps, setReps] = useState<Record<number, Repayment[]>>({});
  const [msg, setMsg] = useState("");

  // форма нового кредита
  const [adding, setAdding] = useState(false);
  const [fName, setFName] = useState("");
  const [fCur, setFCur] = useState("KZT");
  const [fAmount, setFAmount] = useState("");
  const [fRate, setFRate] = useState("");
  const [fStart, setFStart] = useState(today());
  const [fTerm, setFTerm] = useState("24");
  const [fKind, setFKind] = useState("annuity");

  // форма частичного погашения
  const [repayId, setRepayId] = useState<number | null>(null);
  const [rDate, setRDate] = useState(today());
  const [rAmount, setRAmount] = useState("");
  const [rMode, setRMode] = useState<"payment" | "term">("payment");

  // график платежей
  const [schedLoan, setSchedLoan] = useState<Loan | null>(null);
  const [schedRows, setSchedRows] = useState<ScheduleRow[]>([]);
  const [schedErr, setSchedErr] = useState("");

  const loadSchedule = useCallback(async (loanId: number) => {
    try {
      setSchedRows(await invoke<ScheduleRow[]>("loan_schedule", { id: loanId, asOf: today() }));
      setSchedErr("");
    } catch (e) { setSchedErr(String(e)); }
  }, []);

  function openSchedule(loan: Loan) {
    setSchedLoan(loan);
    setSchedRows([]);
    setSchedErr("");
    void loadSchedule(loan.id);
  }

  const load = useCallback(async () => {
    const ls = await invoke<Loan[]>("list_loans");
    setLoans(ls);
    const ss = await invoke<LoanState[]>("loan_states", { asOf: today() });
    const map: Record<number, LoanState> = {};
    for (const s of ss) map[s.loan_id] = s;
    setStates(map);
    const rs: Record<number, Repayment[]> = {};
    for (const l of ls) rs[l.id] = await invoke<Repayment[]>("list_repayments", { id: l.id });
    setReps(rs);
  }, []);

  useEffect(() => { load().catch((e) => setMsg(String(e))); }, [load]);

  async function act(fn: () => Promise<unknown>) {
    setMsg("");
    try { await fn(); await load(); if (schedLoan) void loadSchedule(schedLoan.id); }
    catch (e) { setMsg(String(e)); }
  }

  const [editId, setEditId] = useState<number | null>(null);

  function rateBps(): number {
    return Math.round((parseFloat(fRate.replace(",", ".")) || 0) * 100);
  }

  function startEdit(loan: Loan) {
    setEditId(loan.id); setAdding(true); setMsg("");
    setFName(loan.name); setFCur(loan.currency);
    setFAmount(formatInput(whole(loan.principal)));
    setFRate(String(loan.rate_bp / 100));
    setFStart(loan.start_date); setFTerm(String(loan.term_months)); setFKind(loan.kind);
  }

  function closeForm() {
    setAdding(false); setEditId(null);
    setFName(""); setFAmount(""); setFRate("");
  }

  function submitAdd() {
    void act(async () => {
      const args = {
        name: fName,
        currency: fCur,
        amount: fAmount,
        rateBps: rateBps(),
        startDate: fStart,
        termMonths: Number(fTerm),
        kind: fKind,
      };
      if (editId === null) await invoke("add_loan", args);
      else await invoke("update_loan", { id: editId, ...args });
      closeForm();
    });
  }

  function submitRepay(loanId: number) {
    void act(async () => {
      await invoke("repay_loan", { id: loanId, date: rDate, amount: rAmount, mode: rMode });
      setRepayId(null);
      setRAmount("");
    });
  }

  return (
    <div style={{ padding: "24px", color: "#e5e7eb" }}>
      <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", marginBottom: "20px" }}>
        <h2 style={{ fontSize: "24px", fontWeight: "bold", margin: 0 }}>🏦 Кредиты и ипотека</h2>
        <button style={btnPrimary} onClick={() => { setAdding(!adding); setEditId(null); setMsg(""); }}>{adding ? "Отмена" : "Добавить кредит"}</button>
      </div>

      {msg && <p style={{ color: "#f87171", fontSize: 13 }}>{msg}</p>}

      {adding && (
        <div style={{ background: "#111827", border: "1px solid #374151", borderRadius: 12, padding: 20, marginBottom: 20 }}>
          <h3 style={{ margin: "0 0 12px 0", fontSize: 16 }}>{editId === null ? "Новый кредит" : "Изменение кредита"}</h3>
          <div style={{ display: "grid", gridTemplateColumns: "repeat(auto-fit, minmax(150px, 1fr))", gap: 12, alignItems: "end" }}>
            <label style={label}>Название<input style={input} placeholder="Ипотека" value={fName} onChange={(e) => setFName(e.target.value)} /></label>
            <label style={label}>Валюта
              <select style={input} value={fCur} onChange={(e) => setFCur(e.target.value)}>
                {CURRENCIES.map((c) => <option key={c}>{c}</option>)}
              </select>
            </label>
            <label style={label}>Сумма
              <AmountInput value={fAmount} onChange={setFAmount} placeholder="3 500 000" />
            </label>
            <label style={label}>Ставка, %
              <input style={{ ...input, width: 70 }} inputMode="decimal" placeholder="14,5" value={fRate} onChange={(e) => setFRate(e.target.value)} />
            </label>
            <label style={label}>Дата выдачи
              <input type="date" style={input} value={fStart} onChange={(e) => { setFStart(e.target.value); e.target.blur(); }} />
            </label>
            <label style={label}>Срок, мес.
              <input style={{ ...input, width: 70 }} inputMode="numeric" value={fTerm} onChange={(e) => setFTerm(e.target.value.replace(/\D/g, ""))} />
            </label>
            <label style={label}>Тип платежа
              <select style={input} value={fKind} onChange={(e) => setFKind(e.target.value)}>
                <option value="annuity">Аннуитетный</option>
                <option value="differentiated">Дифференцированный</option>
              </select>
            </label>
            <button style={btnPrimary} onClick={submitAdd}>Сохранить</button>
          </div>
          <p style={{ margin: "10px 0 0 0", fontSize: 12, color: "#6b7280" }}>Сумма — в целых валюте, без копеек. Ставка — годовых.</p>
        </div>
      )}

      {loans.length === 0 && !adding && (
        <p style={{ color: "#9ca3af" }}>Кредитов пока нет. Нажмите «Добавить кредит».</p>
      )}

      <div style={{ display: "grid", gap: "20px" }}>
        {loans.map((loan) => {
          const st = states[loan.id];
          const ratePercent = (loan.rate_bp / 100).toFixed(2);
          return (
            <div key={loan.id} style={{ background: "#111827", border: "1px solid #374151", borderRadius: "12px", padding: "20px" }}>
              <div style={{ display: "flex", justifyContent: "space-between", alignItems: "flex-start", marginBottom: "16px" }}>
                <div>
                  <h3 style={{ fontSize: "18px", fontWeight: "bold", color: "#f3f4f6", margin: "0 0 4px 0" }}>{loan.name}</h3>
                  <span style={{ fontSize: 13, color: "#9ca3af" }}>
                    Старт: {loan.start_date} • Срок: {loan.term_months} мес. • Ставка: {ratePercent}% • {loan.kind === "annuity" ? "Аннуитет" : "Дифференцированный"}
                  </span>
                </div>
                <div style={{ display: "flex", gap: 8, alignItems: "center" }}>
                  <span style={{ background: "#1f2937", padding: "6px 12px", borderRadius: 6, fontSize: 14, color: "#60a5fa" }}>{loan.currency}</span>
                  <button style={btnSecondary} onClick={() => openSchedule(loan)}>График</button>
                  {(reps[loan.id]?.length ?? 0) === 0 && (
                    <button style={btnSecondary} title="Параметры можно менять, пока нет частичных погашений" onClick={() => startEdit(loan)}>Изменить</button>
                  )}
                  {st && !st.closed && (
                    <button style={btnSecondary} onClick={() => { setRepayId(repayId === loan.id ? null : loan.id); setRAmount(""); }}>Частичное погашение</button>
                  )}
                  <DeleteButton text="Удалить" onConfirm={() => { void act(() => invoke("delete_loan", { id: loan.id })); }} />
                </div>
              </div>

              {st && st.closed && (
                <p style={{ margin: "0 0 12px 0", fontSize: 13, color: "#34d399" }}>✔ Кредит полностью погашен (выплачено месяцев: {st.paid_months}).</p>
              )}

              <div style={{ display: "grid", gridTemplateColumns: "repeat(4, 1fr)", gap: "16px", background: "#1f2937", padding: "16px", borderRadius: "8px" }}>
                <div>
                  <div style={{ fontSize: "12px", color: "#9ca3af", marginBottom: 4 }}>Сумма кредита</div>
                  <div style={{ fontSize: "16px", fontWeight: "bold" }}>{whole(loan.principal)}</div>
                </div>
                <div>
                  <div style={{ fontSize: "12px", color: "#9ca3af", marginBottom: 4 }}>Остаток долга</div>
                  <div style={{ fontSize: "16px", fontWeight: "bold", color: "#f87171" }}>{st ? whole(st.remaining_principal) : "—"}</div>
                </div>
                <div>
                  <div style={{ fontSize: "12px", color: "#9ca3af", marginBottom: 4 }}>Платёж в месяц</div>
                  <div style={{ fontSize: "16px", fontWeight: "bold", color: "#fbbf24" }}>{st && !st.closed ? whole(st.monthly_payment) : "—"}</div>
                </div>
                <div>
                  <div style={{ fontSize: "12px", color: "#9ca3af", marginBottom: 4 }}>Тело / Проценты в мес.</div>
                  <div style={{ fontSize: 14, color: "#34d399" }}>
                    {st && !st.closed ? (<>Т: {whole(st.principal_portion)} <br /> П: {whole(st.interest_portion)}</>) : "—"}
                  </div>
                </div>
              </div>

              {(reps[loan.id]?.length ?? 0) > 0 && (
                <div style={{ marginTop: 14 }}>
                  <div style={{ fontSize: 12, color: "#9ca3af", marginBottom: 6 }}>Частичные погашения (можно отменить — график пересчитается)</div>
                  {reps[loan.id].map((r) => (
                    <div key={r.id} style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 10, padding: "6px 10px", background: "#0b1220", border: "1px solid #1f2937", borderRadius: 6, marginBottom: 6, fontSize: 13 }}>
                      <span style={{ color: "#d1d5db" }}>
                        {r.date} — {whole(r.amount)} {loan.currency}
                        <span style={{ color: "#6b7280", marginLeft: 8, fontSize: 11 }}>({r.mode === "payment" ? "уменьш. платежа" : "уменьш. срока"})</span>
                      </span>
                      <DeleteButton
                        text="Удалить"
                        onConfirm={() => { void act(() => invoke("delete_repayment", { id: r.id })); }}
                      />
                    </div>
                  ))}
                </div>
              )}

              {repayId === loan.id && st && !st.closed && (
                <div style={{ marginTop: 16, background: "#0b1220", border: "1px solid #374151", borderRadius: 8, padding: 16 }}>
                  <div style={{ display: "flex", gap: 12, flexWrap: "wrap", alignItems: "end" }}>
                    <label style={label}>Дата погашения
                      <input type="date" style={input} value={rDate} onChange={(e) => { setRDate(e.target.value); e.target.blur(); }} />
                    </label>
                    <label style={label}>Сумма
                      <AmountInput value={rAmount} onChange={setRAmount} placeholder="500 000" />
                    </label>
                    <label style={label}>Что уменьшаем
                      <select style={input} value={rMode} onChange={(e) => setRMode(e.target.value as "payment" | "term")}>
                        <option value="payment">Платёж (срок тот же)</option>
                        <option value="term">Срок (платёж тот же)</option>
                      </select>
                    </label>
                    <button style={btnPrimary} disabled={!rAmount} onClick={() => submitRepay(loan.id)}>Погасить</button>
                    <button style={btnSecondary} onClick={() => setRepayId(null)}>Отмена</button>
                  </div>
                  <p style={{ margin: "10px 0 0 0", fontSize: 12, color: "#6b7280" }}>
                    Погашение идёт в тело долга. Остаток на сегодня: {whole(st.remaining_principal)} {loan.currency}.
                  </p>
                </div>
              )}
            </div>
          );
        })}
      </div>

      {schedLoan && (
        <div
          onClick={() => setSchedLoan(null)}
          style={{ position: "fixed", inset: 0, background: "rgba(0,0,0,0.6)", display: "flex", alignItems: "center", justifyContent: "center", zIndex: 100, padding: 24 }}
        >
          <div
            onClick={(e) => e.stopPropagation()}
            style={{ background: "#111827", border: "1px solid #374151", borderRadius: 12, maxWidth: 860, width: "100%", maxHeight: "80vh", display: "flex", flexDirection: "column" }}
          >
            <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", padding: "14px 20px", borderBottom: "1px solid #374151" }}>
              <div>
                <h3 style={{ margin: 0, fontSize: 16 }}>График платежей: {schedLoan.name}</h3>
                <span style={{ fontSize: 12, color: "#9ca3af" }}>
                  {whole(schedLoan.principal)} {schedLoan.currency} • {(schedLoan.rate_bp / 100).toFixed(2)}% • {schedLoan.term_months} мес. • {schedLoan.kind === "annuity" ? "аннуитет" : "дифференцированный"}
                </span>
              </div>
              <button onClick={() => setSchedLoan(null)} style={{ background: "none", border: "none", color: "#9ca3af", fontSize: 18, cursor: "pointer" }}>✕</button>
            </div>
            <div style={{ overflow: "auto", padding: "0 8px 8px 8px" }}>
              {schedErr && <p style={{ color: "#f87171", fontSize: 13 }}>{schedErr}</p>}
              {!schedErr && schedRows.length === 0 && <p style={{ color: "#9ca3af" }}>Нет данных.</p>}
              {schedRows.length > 0 && (
                <table style={{ width: "100%", borderCollapse: "collapse", fontSize: 12 }}>
                  <thead>
                    <tr style={{ color: "#9ca3af", position: "sticky", top: 0, background: "#111827" }}>
                      <th style={{ padding: "8px 6px", textAlign: "left" }}>№</th>
                      <th style={{ padding: "8px 6px", textAlign: "left" }}>Дата</th>
                      <th style={{ padding: "8px 6px", textAlign: "right" }}>Платёж</th>
                      <th style={{ padding: "8px 6px", textAlign: "right" }}>Проценты</th>
                      <th style={{ padding: "8px 6px", textAlign: "right" }}>Тело</th>
                      <th style={{ padding: "8px 6px", textAlign: "right" }}>Догашение</th>
                      <th style={{ padding: "8px 6px", textAlign: "right" }}>Остаток</th>
                      <th style={{ padding: "8px 6px", textAlign: "left" }}></th>
                    </tr>
                  </thead>
                  <tbody>
                    {schedRows.map((r) => (
                      <tr key={r.no} style={{ borderBottom: "1px solid #1f2937", color: r.status === "paid" ? "#6b7280" : "#e5e7eb", background: r.repayment_minor > 0 ? "#0b2417" : undefined }}>
                        <td style={{ padding: "6px" }}>{r.no}</td>
                        <td style={{ padding: "6px" }}>{r.date}</td>
                        <td style={{ padding: "6px", textAlign: "right" }}>{whole(r.payment)}</td>
                        <td style={{ padding: "6px", textAlign: "right", color: "#f87171" }}>{whole(r.interest)}</td>
                        <td style={{ padding: "6px", textAlign: "right", color: "#34d399" }}>{whole(r.body)}</td>
                        <td style={{ padding: "6px", textAlign: "right", color: "#fbbf24" }}>{r.repayment_minor > 0 ? whole(r.repayment) : ""}</td>
                        <td style={{ padding: "6px", textAlign: "right" }}>{whole(r.balance_after)}</td>
                        <td style={{ padding: "6px", fontSize: 11, whiteSpace: "nowrap" }}>{r.status === "paid" ? "✔ оплачен" : "план"}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}
            </div>
            <div style={{ padding: "10px 20px", borderTop: "1px solid #374151", fontSize: 11, color: "#6b7280" }}>
              Зелёной строкой подсвечены периоды с частичными погашениями. План после погашения пересчитывается автоматически.
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { AmountInput, Amt, DateText, DeleteButton, formatInput, today, whole } from "./ui";

type Category = { id: number; name: string; type: string; is_interest: boolean };
type Operation = {
  id: number; date: string; type: string; currency: string;
  amount_minor: number; amount: string;
  category_id: number | null; category_name: string | null; comment: string | null;
  rule_id: number | null; recurrence: string | null;
};
type OpRule = {
  id: number; date: string; type: string; currency: string;
  to_currency: string | null; rate_scaled: number | null; rate: string | null;
  amount_minor: number; amount: string;
  category_id: number | null; category_name: string | null; comment: string | null;
  recurrence: string; recurrence_count: number | null; recurrence_end: string | null;
  next_due: string | null; done_count: number;
};

const CURRENCIES = ["KZT", "USD", "EUR", "RUB"];
const RECURRENCE_LABEL: Record<string, string> = { daily: "ежедневно", weekly: "еженедельно", monthly: "ежемесячно", yearly: "ежегодно" };

/** Первая дата прошлого месяца (ISO) — старт фильтра по умолчанию. */
function prevMonthStart(): string {
  const d = new Date();
  const y = d.getMonth() === 0 ? d.getFullYear() - 1 : d.getFullYear();
  const m = d.getMonth() === 0 ? 12 : d.getMonth(); // 0-based номер текущего месяца == номер прошлого
  return `${y}-${String(m).padStart(2, "0")}-01`;
}

/** Дней от сегодня до даты ISO (UTC-арифметика, без часовых поясов). */
function daysTo(iso: string): number {
  const [y, m, d] = iso.split("-").map(Number);
  const t = today().split("-").map(Number);
  return Math.round((Date.UTC(y, m - 1, d) - Date.UTC(t[0], t[1] - 1, t[2])) / 86400000);
}

function dueLabel(iso: string): string {
  const n = daysTo(iso);
  if (n === 0) return "сегодня";
  if (n === 1) return "завтра";
  if (n > 1) return `через ${n} дн.`;
  return `${-n} дн. назад`;
}

const input = { padding: "6px 10px", borderRadius: 6, border: "1px solid #4b5563", background: "#1f2937", color: "#f3f4f6", fontSize: 14 };
const label = { fontSize: 12, color: "#9ca3af", display: "flex", flexDirection: "column" as const, gap: 4 };
const btnPrimary = { padding: "6px 14px", borderRadius: 6, border: "none", background: "#2563eb", color: "#fff", cursor: "pointer", fontSize: 14 };
const btnSecondary = { padding: "6px 14px", borderRadius: 6, border: "1px solid #4b5563", background: "#1f2937", color: "#e5e7eb", cursor: "pointer", fontSize: 14 };
const th = { padding: "8px 10px", textAlign: "left" as const, color: "#9ca3af", fontWeight: 600, fontSize: 12, borderBottom: "1px solid #374151", position: "sticky" as const, top: 0, background: "#111827" };
const thR = { ...th, textAlign: "right" as const };
const td = { padding: "8px 10px", fontSize: 13, borderBottom: "1px solid #1f2937" };
const tdR = { ...td, textAlign: "right" as const };
const badge = { background: "#1e3a8a", color: "#bfdbfe", padding: "2px 8px", borderRadius: 6, fontSize: 11, whiteSpace: "nowrap" as const };
const card = { background: "#111827", border: "1px solid #374151", borderRadius: 12, padding: 20, marginBottom: 20 };

export function OperationsTab({ hide }: { hide: boolean }) {
  const [rows, setRows] = useState<Operation[]>([]);
  const [rules, setRules] = useState<OpRule[]>([]);
  const [cats, setCats] = useState<Category[]>([]);
  const [msg, setMsg] = useState("");
  const [info, setInfo] = useState("");

  // фильтры: по умолчанию — движения с начала предыдущего месяца по сегодня
  const [fFrom, setFFrom] = useState(prevMonthStart);
  const [fTo, setFTo] = useState(today());
  // блок расписаний: свёрнут по умолчанию, выбор сохраняется между запусками
  const [rulesOpen, setRulesOpen] = useState(() => localStorage.getItem("ops.rulesOpen") === "1");
  const [showOldRules, setShowOldRules] = useState(false);
  const [fType, setFType] = useState("");
  const [fCat, setFCat] = useState("");

  // форма
  const [adding, setAdding] = useState(false);
  const [date, setDate] = useState(today());
  const [opType, setOpType] = useState("expense");
  const [currency, setCurrency] = useState("KZT");
  const [amount, setAmount] = useState("");
  const [catId, setCatId] = useState("");
  const [comment, setComment] = useState("");
  const [editId, setEditId] = useState<number | null>(null);
  const [ruleEditId, setRuleEditId] = useState<number | null>(null);

  // пересчёт в другую валюту
  const [toCur, setToCur] = useState("");
  const [rate, setRate] = useState("");

  // регулярность
  const [recurring, setRecurring] = useState(false);
  const [interval, setInterval] = useState("monthly");
  const [count, setCount] = useState("");
  const [until, setUntil] = useState("");

  const load = useCallback(async () => {
    setRows(await invoke<Operation[]>("list_operations", {
      dateFrom: fFrom || null, dateTo: fTo || null, opType: fType || null, categoryId: fCat ? Number(fCat) : null,
    }));
    setRules(await invoke<OpRule[]>("list_rules"));
  }, [fFrom, fTo, fType, fCat]);

  useEffect(() => { load().catch((e) => setMsg(String(e))); }, [load]);
  useEffect(() => { invoke<Category[]>("list_categories").then(setCats).catch((e) => setMsg(String(e))); }, []);

  function resetForm() {
    setEditId(null); setRuleEditId(null); setAmount(""); setComment(""); setCatId("");
    setRecurring(false); setCount(""); setUntil(""); setInterval("monthly");
    setToCur(""); setRate("");
  }

  function startEditRule(r: OpRule) {
    setAdding(true); setMsg(""); setInfo(""); setEditId(null); setRuleEditId(r.id);
    setDate(r.date); setOpType(r.type); setCurrency(r.currency);
    setAmount(formatInput(whole(r.amount)));
    setCatId(r.category_id ? String(r.category_id) : ""); setComment(r.comment ?? "");
    setToCur(r.to_currency ?? ""); setRate(r.rate ?? "");
    setRecurring(true); setInterval(r.recurrence);
    setCount(r.recurrence_count ? String(r.recurrence_count) : "");
    setUntil(r.recurrence_end ?? "");
  }

  async function save() {
    setMsg(""); setInfo("");
    if (!catId && !comment.trim()) { setMsg("Укажите категорию или напишите комментарий — иначе проводку не найти"); return; }
    const conv = { toCurrency: toCur || null, rate: rate || null };
    try {
      if (ruleEditId !== null) {
        const made = await invoke<number>("update_rule", {
          id: ruleEditId, currency, amount,
          categoryId: catId ? Number(catId) : null, comment: comment || null,
          recurrence: interval,
          recurrenceCount: count ? Number(count) : null,
          recurrenceEnd: until || null,
          ...conv,
        });
        setInfo(made > 0
          ? `Расписание обновлено; дозагружено ${made} проводок за прошедшие даты.`
          : "Расписание обновлено — изменения применятся к новым проводкам.");
        resetForm();
      } else if (editId !== null) {
        await invoke("update_operation", {
          id: editId, date, opType, currency, amount,
          categoryId: catId ? Number(catId) : null, comment: comment || null,
        });
        resetForm();
        setAdding(false);
      } else if (recurring) {
        const [ruleId, made] = await invoke<[number, number]>("add_rule", {
          date, opType, currency, amount,
          categoryId: catId ? Number(catId) : null, comment: comment || null,
          recurrence: interval,
          recurrenceCount: count ? Number(count) : null,
          recurrenceEnd: until || null,
          ...conv,
        });
        const rule = (await invoke<OpRule[]>("list_rules")).find((r) => r.id === ruleId);
        setInfo(`Расписание создано: уже проведено ${made} шт. за прошедшие даты${rule?.next_due ? `, следующая — ${rule.next_due}` : " (расписание уже завершено)"}.`);
        resetForm();
      } else {
        await invoke("add_operation", {
          date, opType, currency, amount,
          categoryId: catId ? Number(catId) : null, comment: comment || null,
          ...conv,
        });
        resetForm();
      }
      await load();
    } catch (e) { setMsg(String(e)); }
  }

  function startEdit(o: Operation) {
    setAdding(true); setEditId(o.id);
    setDate(o.date); setOpType(o.type); setCurrency(o.currency);
    setAmount(formatInput(whole(o.amount))); setCatId(o.category_id ? String(o.category_id) : "");
    setComment(o.comment ?? "");
  }

  async function act(fn: () => Promise<unknown>) {
    setMsg("");
    try { await fn(); await load(); } catch (e) { setMsg(String(e)); }
  }

  // итоги по каждой валюте отдельно: складывать USD с KZT в одно число некорректно
  const sums: Record<string, number> = {};
  for (const o of rows) {
    sums[o.currency] = (sums[o.currency] ?? 0) + (o.type === "expense" ? -o.amount_minor : o.amount_minor);
  }
  const sumCurs = Object.entries(sums).filter(([, v]) => v !== 0).sort(([a], [b]) => CURRENCIES.indexOf(a) - CURRENCIES.indexOf(b));
  const mixed = sumCurs.length > 1;

  return (
    <div style={{ padding: "24px", color: "#e5e7eb" }}>
      <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", marginBottom: 20 }}>
        <h2 style={{ fontSize: 24, fontWeight: "bold", margin: 0 }}>🧾 Операции</h2>
        <button style={btnPrimary} onClick={() => { setAdding(!adding); if (adding) resetForm(); setMsg(""); setInfo(""); }}>{adding ? "Отмена" : "Добавить операцию"}</button>
      </div>

      <p style={{ fontSize: 12, color: "#6b7280", marginTop: -8, marginBottom: 16 }}>
        Операции на баланс не влияют — они нужны для анализа движения денег в отчёте. Проводки идут в хронологическом порядке.
      </p>

      {msg && <p style={{ color: "#f87171", fontSize: 13 }}>{msg}</p>}
      {info && <p style={{ color: "#34d399", fontSize: 13 }}>{info}</p>}

      {adding && (
        <div style={card}>
          <h3 style={{ margin: "0 0 12px 0", fontSize: 16 }}>
            {ruleEditId !== null ? "Изменение расписания" : editId === null ? "Новая операция" : "Изменение операции"}
          </h3>
          <div style={{ display: "grid", gridTemplateColumns: "repeat(auto-fit, minmax(150px, 1fr))", gap: 12, alignItems: "end" }}>
            <label style={label}>Дата
              <DateText value={date} onChange={setDate} style={input} disabled={ruleEditId !== null} />
            </label>
            <label style={label}>Тип
              <select style={input} value={opType} onChange={(e) => { setOpType(e.target.value); setCatId(""); }} disabled={ruleEditId !== null}>
                <option value="expense">Расход</option>
                <option value="income">Доход</option>
              </select>
            </label>
            <label style={label}>Валюта ввода
              <select style={input} value={currency} onChange={(e) => setCurrency(e.target.value)}>
                {CURRENCIES.map((c) => <option key={c}>{c}</option>)}
              </select>
            </label>
            <label style={label}>Сумма
              <AmountInput value={amount} onChange={setAmount} placeholder="0" />
            </label>
            <label style={label}>Пересчитать в
              <select style={input} value={toCur} onChange={(e) => setToCur(e.target.value)}>
                <option value="">— не пересчитывать —</option>
                {CURRENCIES.filter((c) => c !== currency).map((c) => <option key={c} value={c}>{c}</option>)}
              </select>
            </label>
            <label style={label}>Курс (то за 1 вводимой)
              <input style={input} inputMode="decimal" placeholder={toCur ? "пусто = курс НБРК на дату" : "—"} value={rate} onChange={(e) => setRate(e.target.value)} disabled={!toCur} />
            </label>
            <label style={label}>Категория
              <select style={input} value={catId} onChange={(e) => setCatId(e.target.value)}>
                <option value="">— не выбрана —</option>
                {cats.filter((c) => c.type === opType).map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}
              </select>
            </label>
            <label style={label}>Комментарий
              <input style={input} placeholder="если без категории — обязателен" value={comment} onChange={(e) => setComment(e.target.value)} />
            </label>
          </div>

          {ruleEditId === null && editId === null && (
            <div style={{ marginTop: 16, borderTop: "1px solid #1f2937", paddingTop: 14 }}>
              <label style={{ display: "flex", alignItems: "center", gap: 8, fontSize: 13, cursor: "pointer" }}>
                <input type="checkbox" checked={recurring} onChange={(e) => setRecurring(e.target.checked)} />
                Регулярная операция — расписание (зарплата, учёба, квартплата и т.п.)
              </label>
              {recurring && (
                <div style={{ display: "grid", gridTemplateColumns: "repeat(auto-fit, minmax(150px, 1fr))", gap: 12, alignItems: "end", marginTop: 12 }}>
                  <label style={label}>Периодичность
                    <select style={input} value={interval} onChange={(e) => setInterval(e.target.value)}>
                      <option value="daily">Ежедневно</option>
                      <option value="weekly">Еженедельно</option>
                      <option value="monthly">Ежемесячно</option>
                      <option value="yearly">Ежегодно</option>
                    </select>
                  </label>
                  <label style={label}>Число операций
                    <input style={{ ...input, width: 110 }} inputMode="numeric" placeholder="без ограничений" value={count} onChange={(e) => setCount(e.target.value.replace(/\D/g, ""))} />
                  </label>
                  <label style={label}>Повторять до
                    <DateText value={until} onChange={setUntil} style={input} />
                  </label>
                </div>
              )}
              <p style={{ fontSize: 12, color: "#6b7280", margin: "10px 0 0 0" }}>
                {recurring
                  ? "Создадутся только операции за уже прошедшие даты; остальные будут добавляться при запуске программы, когда придёт их день. Дата, число операций и курс фиксируются в расписании."
                  : "Разовая операция."}
              </p>
            </div>
          )}

          {ruleEditId !== null && (
            <div style={{ marginTop: 16, borderTop: "1px solid #1f2937", paddingTop: 14 }}>
              <div style={{ display: "grid", gridTemplateColumns: "repeat(auto-fit, minmax(150px, 1fr))", gap: 12, alignItems: "end" }}>
                <label style={label}>Периодичность
                  <select style={input} value={interval} onChange={(e) => setInterval(e.target.value)}>
                    <option value="daily">Ежедневно</option>
                    <option value="weekly">Еженедельно</option>
                    <option value="monthly">Ежемесячно</option>
                    <option value="yearly">Ежегодно</option>
                  </select>
                </label>
                <label style={label}>Число операций
                  <input style={{ ...input, width: 110 }} inputMode="numeric" placeholder="без ограничений" value={count} onChange={(e) => setCount(e.target.value.replace(/\D/g, ""))} />
                </label>
                <label style={label}>Повторять до
                  <DateText value={until} onChange={setUntil} style={input} />
                </label>
              </div>
              <p style={{ fontSize: 12, color: "#6b7280", margin: "10px 0 0 0" }}>
                Уже созданные проводки не меняются — новые параметры повлияют только на будущие даты. Если расписание завершилось,
                увеличьте лимит или отодвиньте окончание — оно возобновится и догонит пропущенные прошедшие даты.
              </p>
            </div>
          )}

          {editId !== null && (
            <p style={{ fontSize: 12, color: "#6b7280", margin: "12px 0 0 0" }}>Проводка, созданная расписанием, правится как обычная: изменения коснутся только её.</p>
          )}

          <div style={{ display: "flex", gap: 8, marginTop: 16 }}>
            <button style={btnPrimary} disabled={!amount} onClick={save}>{(editId !== null || ruleEditId !== null) ? "Обновить" : "Сохранить"}</button>
            <button style={btnSecondary} onClick={() => { resetForm(); setAdding(false); }}>Отмена</button>
          </div>
        </div>
      )}

      {rules.length > 0 && (() => {
        const active = rules.filter((r) => r.next_due).sort((a, b) => a.next_due!.localeCompare(b.next_due!));
        const done = rules.filter((r) => !r.next_due).sort((a, b) => b.date.localeCompare(a.date));
        const shown = showOldRules ? [...active, ...done] : active;
        const soonest = active[0];
        const name = (r: OpRule) => r.category_name ?? (r.type === "income" ? "доход" : "расход");
        return (
        <div style={card}>
          <div
            style={{ display: "flex", alignItems: "center", gap: 10, cursor: "pointer", userSelect: "none" }}
            onClick={() => setRulesOpen((v) => { localStorage.setItem("ops.rulesOpen", v ? "0" : "1"); return !v; })}
          >
            <span style={{ color: "#6b7280", fontSize: 10, transition: "transform .12s", transform: rulesOpen ? "rotate(90deg)" : "none" }}>▶</span>
            <h3 style={{ margin: 0, fontSize: 16 }}>Расписания <span style={{ color: "#6b7280", fontSize: 12, fontWeight: 400 }}>{active.length}{done.length ? ` + ${done.length} заверш.` : ""}</span></h3>
            {!rulesOpen && soonest && (
              <span style={{ fontSize: 12, color: "#6b7280" }}>ближайшее: {soonest.next_due} ({dueLabel(soonest.next_due!)}) — {name(soonest)}</span>
            )}
            {rulesOpen && done.length > 0 && (
              <label style={{ marginLeft: "auto", display: "flex", gap: 6, alignItems: "center", fontSize: 12, color: "#9ca3af", cursor: "pointer" }}
                     onClick={(e) => e.stopPropagation()}>
                <input type="checkbox" checked={showOldRules} onChange={(e) => setShowOldRules(e.target.checked)} style={{ accentColor: "#2563eb" }} />
                показать завершённые
              </label>
            )}
          </div>
          {rulesOpen && (
            <>
          <div style={{ display: "grid", gap: 8, marginTop: 12 }}>
            {shown.length === 0 && <div style={{ color: "#6b7280", fontSize: 13 }}>Активных расписаний нет — включите завершённые, чтобы посмотреть историю.</div>}
            {shown.map((r) => (
              <div key={r.id} style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 10, padding: "8px 12px", background: "#0b1220", border: "1px solid #1f2937", borderRadius: 8, fontSize: 13, flexWrap: "wrap", opacity: r.next_due ? 1 : 0.5 }}>
                <span style={{ display: "flex", gap: 8, alignItems: "center", flexWrap: "wrap" }}>
                  <span style={badge}>🔁 {RECURRENCE_LABEL[r.recurrence]}</span>
                  <span>{name(r)}{r.comment ? ` · ${r.comment}` : ""}</span>
                  <span style={{ color: "#9ca3af" }}>
                    с {r.date}{r.recurrence_end ? ` до ${r.recurrence_end}` : ""} • {whole(r.amount)} {r.currency}
                    {r.to_currency ? <> → <b style={{ color: "#fbbf24" }}>{r.to_currency}</b> {r.rate ? `по курсу ${r.rate}` : "по курсу НБРК на дату"}</> : null}
                  </span>
                </span>
                <span style={{ display: "flex", gap: 10, alignItems: "center" }}>
                  <span style={{ fontSize: 12, color: r.next_due ? "#9ca3af" : "#6b7280" }}>
                    {r.done_count}{r.recurrence_count ? `/${r.recurrence_count}` : ""} {r.next_due ? <>• далее {r.next_due} ({dueLabel(r.next_due)})</> : "• завершено"}
                  </span>
                  <button style={btnSecondary} onClick={() => startEditRule(r)}>Изменить</button>
                  <DeleteButton text="Удалить расписание" onConfirm={() => { void act(() => invoke("delete_rule", { id: r.id })); }} />
                </span>
              </div>
            ))}
          </div>
          <p style={{ fontSize: 11, color: "#6b7280", margin: "10px 0 0 0" }}>Удаление расписания убирает и все созданные им проводки.</p>
            </>
          )}
        </div>
        );
      })()}

      <div style={{ display: "grid", gridTemplateColumns: "repeat(auto-fit, minmax(140px, 1fr))", gap: 12, alignItems: "end", background: "#111827", border: "1px solid #374151", borderRadius: 12, padding: 16, marginBottom: 16 }}>
        <label style={label}>С даты
          <DateText value={fFrom} onChange={setFFrom} style={input} />
        </label>
        <label style={label}>По дату
          <DateText value={fTo} onChange={setFTo} style={input} />
        </label>
        <label style={label}>Тип
          <select style={input} value={fType} onChange={(e) => setFType(e.target.value)}>
            <option value="">Все</option>
            <option value="expense">Расходы</option>
            <option value="income">Доходы</option>
          </select>
        </label>
        <label style={label}>Категория
          <select style={input} value={fCat} onChange={(e) => setFCat(e.target.value)}>
            <option value="">Все</option>
            {cats.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}
          </select>
        </label>
        <label style={label}>&nbsp;
          <button style={btnSecondary} onClick={() => { setFFrom(""); setFTo(""); }}>За всё время</button>
        </label>
        <div style={{ fontSize: 12, color: "#9ca3af" }}>
          Найдено: {rows.length}
          <div style={{ fontSize: 15, fontWeight: 600, opacity: 0.75, display: "flex", gap: 14, flexWrap: "wrap", fontVariantNumeric: "tabular-nums" }}>
            {sumCurs.length === 0 && <span style={{ color: "#6b7280" }}>—</span>}
            {sumCurs.map(([cur, v]) => (
              <span key={cur} style={{ color: hide ? "#6b7280" : (v < 0 ? "#f87171" : "#34d399") }}>
                {mixed ? "≈ " : ""}{v < 0 ? "−" : "+"}{hide ? "••••" : whole((Math.abs(v) / 100).toFixed(2))} <span style={{ fontSize: 11, color: "#6b7280", fontWeight: 400 }}>{cur}</span>
              </span>
            ))}
          </div>
          <div style={{ fontSize: 10, color: "#6b7280" }}>{mixed ? "по каждой валюте отдельно, ≈ — без пересчёта в общую" : "итог по всем проводкам"}</div>
        </div>
      </div>

      {rows.length === 0 ? (
        <p style={{ color: "#9ca3af" }}>Операций нет.</p>
      ) : (
        <div style={{ background: "#111827", border: "1px solid #374151", borderRadius: 12, overflow: "auto", maxHeight: "60vh" }}>
          <table style={{ width: "100%", borderCollapse: "collapse" }}>
            <thead>
              <tr>
                <th style={th}>Дата</th>
                <th style={thR}>Сумма</th>
                <th style={th}>Валюта</th>
                <th style={th}>Категория</th>
                <th style={th}>Комментарий</th>
                <th style={th}></th>
              </tr>
            </thead>
            <tbody>
              {rows.map((o) => (
                <tr key={o.id} style={editId === o.id ? { background: "#1e293b" } : undefined}>
                  <td style={td}>{o.date}</td>
                  <td style={tdR}><span style={{ whiteSpace: "nowrap" }}><Amt a={o.amount} hide={hide} neg={o.type === "expense"} /></span></td>
                  <td style={td}>{o.currency}</td>
                  <td style={td}>{o.category_name ?? "—"}</td>
                  <td style={{ ...td, color: "#9ca3af" }}>
                    {o.comment ?? ""}
                    {o.recurrence && <span style={{ ...badge, marginLeft: 6 }} title="проводка создана расписанием">🔁 {RECURRENCE_LABEL[o.recurrence]}</span>}
                  </td>
                  <td style={td}>
                    <div style={{ display: "flex", gap: 6, justifyContent: "flex-end" }}>
                      <button style={btnSecondary} onClick={() => startEdit(o)}>Изменить</button>
                      <DeleteButton onConfirm={() => { void act(() => invoke("delete_operation", { id: o.id })); }} />
                    </div>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}

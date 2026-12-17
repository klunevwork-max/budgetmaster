import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Amt, isoToUi, today } from "./ui";

type CfItem = {
  src: string; name: string; schedule: string; currency: string;
  native: string; monthly_minor: number; monthly: string;
  pays_this_month: boolean; next_payout: string | null;
  window_from: string; window_to: string;
};
type CashFlow = {
  as_of: string; month_from: string; month_to: string;
  incomes: CfItem[]; passive: CfItem[]; expenses: CfItem[];
  income_total: string; passive_total: string; expense_total: string; net: string;
  tax_total: string; tax_total_minor: number; tax_items: number; no_taxes: boolean;
  disp_currency: string;
  warnings: string[];
};

const card = { background: "#111827", border: "1px solid #374151", borderRadius: 12, padding: 20 };
const kpi = { background: "#1f2937", border: "1px solid #374151", borderRadius: 12, padding: "16px 20px" };
const kpiLabel = { fontSize: 12, color: "#9ca3af", textTransform: "uppercase" as const, fontWeight: 700, letterSpacing: ".4px", marginBottom: 6 };
const kpiValue = { fontSize: 24, fontWeight: 700, fontVariantNumeric: "tabular-nums" as const };
const rowName = { color: "#e5e7eb" };
const rowMeta = { color: "#6b7280", fontSize: 12, marginTop: 2 };
const rowSum = { fontVariantNumeric: "tabular-nums" as const, whiteSpace: "nowrap" as const, fontWeight: 600 };
const SRC_BADGE: Record<string, { text: string; bg: string; fg: string }> = {
  rule: { text: "расписание", bg: "#1e3a8a", fg: "#bfdbfe" },
  deposit: { text: "вклад", bg: "#14532d", fg: "#bbf7d0" },
  loan: { text: "кредит", bg: "#7f1d1d", fg: "#fecaca" },
};

/** Валюты отображения плана: символ, название и порядок кнопок. */
const CURS = ["RUB", "KZT", "USD", "EUR"];
const SYM: Record<string, string> = { KZT: "₸", RUB: "₽", USD: "$", EUR: "€" };
const CUR_IN: Record<string, string> = { KZT: "в тенге", RUB: "в рубли", USD: "в доллары", EUR: "в евро" };
const sym = (c: string) => SYM[c] ?? c;
const tag = (bg: string, fg: string): React.CSSProperties => ({
  background: bg, color: fg, padding: "1px 8px", borderRadius: 6, fontSize: 11, whiteSpace: "nowrap",
});

/** 1 строка / 2 строки / 5 строк */
function plural(n: number): string {
  const d = Math.abs(n) % 100, s = d % 10;
  if (d > 10 && d < 20) return "строк";
  if (s > 1 && s < 5) return "строки";
  if (s === 1) return "строка";
  return "строк";
}

/** Подсказка для строк, где в этом месяце начисление есть, а выплаты нет. */
function theoryHint(i: CfItem): string {
  const range = `${isoToUi(i.window_from)} — ${isoToUi(i.window_to)}`;
  const payout = i.next_payout ? `Ближайшая выплата: ${isoToUi(i.next_payout)}.` : "Выплата — в конце срока.";
  return `Начисление за ${range} — теоретическое, в этом месяце деньги не приходят. ${payout}`;
}

function ItemRow({ i, hide, disp }: { i: CfItem; hide: boolean; disp: string }) {
  const b = SRC_BADGE[i.src] ?? { text: i.src, bg: "#374151", fg: "#e5e7eb" };
  const foreign = i.currency !== disp;
  const theory = !i.pays_this_month;
  return (
    <div title={theory ? theoryHint(i) : undefined} style={{ display: "flex", justifyContent: "space-between", gap: 16, padding: "8px 0", borderBottom: "1px solid #1f2937", alignItems: "baseline", opacity: theory ? 0.72 : 1 }}>
      <div>
        <span style={rowName}>{i.name}</span>{" "}
        <span style={tag(b.bg, b.fg)}>{b.text}</span>{" "}
        {theory && <span style={tag("#4b5563", "#d1d5db")} title={theoryHint(i)}>теоретически</span>}
        <div style={rowMeta}>
          {i.schedule}
          {theory && i.next_payout && <span style={{ color: "#9ca3af" }}> · выплата {isoToUi(i.next_payout)}</span>}
        </div>
      </div>
      <div style={{ textAlign: "right" }}>
        <div style={{ ...rowSum, color: theory ? "#9ca3af" : undefined }}><Amt a={i.monthly} hide={hide} /> {sym(disp)}</div>
        {foreign && <div style={rowMeta}>≈ {hide ? "•••" : i.native} {i.currency}</div>}
      </div>
    </div>
  );
}

export function CashFlowTab({ hide }: { hide: boolean }) {
  const [cf, setCf] = useState<CashFlow | null>(null);
  const [msg, setMsg] = useState("");
  // как в отчёте: расписания с категорией «Налог*» можно исключить из плана
  const [noTax, setNoTax] = useState(() => localStorage.getItem("budgetmaster_cf_no_tax") === "1");
  // валюта отображения: по умолчанию рубли
  const [cur, setCur] = useState(() => localStorage.getItem("budgetmaster_cf_cur") || "RUB");

  const load = useCallback(async () => {
    try {
      setCf(await invoke<CashFlow>("cash_flow", { asOf: today(), noTaxes: noTax, currency: cur }));
      setMsg("");
    } catch (e) { setMsg(String(e)); }
  }, [noTax, cur]);

  useEffect(() => { localStorage.setItem("budgetmaster_cf_no_tax", noTax ? "1" : "0"); }, [noTax]);
  useEffect(() => { localStorage.setItem("budgetmaster_cf_cur", cur); }, [cur]);

  useEffect(() => {
    load().catch((e) => setMsg(String(e)));
    let t: number | undefined;
    const un = listen("rates-updated", () => { clearTimeout(t); t = window.setTimeout(() => load(), 500); });
    return () => { clearTimeout(t); un.then((f) => f()); };
  }, [load]);

  const totalCls = (v: string) => (v.trim().startsWith("-") ? "#f87171" : "#4ade80");

  return (
    <div style={{ padding: 24, color: "#e5e7eb" }}>
      <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", marginBottom: 8, gap: 12, flexWrap: "wrap" }}>
        <h2 style={{ fontSize: 24, fontWeight: "bold", margin: 0 }}>📊 Денежный поток</h2>
        <div style={{ display: "flex", alignItems: "center", gap: 14 }}>
          <div style={{ display: "flex", border: "1px solid #374151", borderRadius: 8, overflow: "hidden" }} role="group" aria-label="Валюта отображения">
            {CURS.map((c) => (
              <button key={c} onClick={() => setCur(c)} title={CUR_IN[c].slice(2)} style={{
                padding: "5px 11px", fontSize: 14, cursor: "pointer", border: "none",
                background: cur === c ? "#2563eb" : "#1f2937", color: cur === c ? "#fff" : "#9ca3af",
              }}>{SYM[c]}</button>
            ))}
          </div>
          <label style={{ display: "flex", alignItems: "center", gap: 8, cursor: "pointer", fontSize: 13, color: "#d1d5db" }} title="Расписания с категорией «Налог», «Налоги» и т. п.">
            <input
              type="checkbox"
              style={{ width: 16, height: 16 }}
              checked={noTax}
              onChange={(e) => setNoTax(e.target.checked)}
            />
            исключить налоги
          </label>
          <button onClick={() => load()} style={{ padding: "6px 12px", borderRadius: 6, border: "1px solid #4b5563", background: "transparent", color: "#e5e7eb", cursor: "pointer" }}>Обновить</button>
        </div>
      </div>
      <p style={{ fontSize: 12, color: "#6b7280", marginTop: 0, marginBottom: 16 }}>
        Месячный план: активные расписания регулярных операций, проценты по вкладам за текущий календарный месяц
        (первый месяц — с даты открытия, последний — до даты возврата) и обязательные платежи по кредитам.
        {cf && cf.disp_currency !== "KZT" ? `Все суммы пересчитаны ${CUR_IN[cf.disp_currency] ?? cf.disp_currency}` : "Иностранные валюты пересчитаны в тенге"} по курсу НБРК на сегодня.
      </p>
      {msg && <div style={{ background: "#7f1d1d", color: "#fecaca", padding: 12, borderRadius: 8, marginBottom: 16 }}>{msg}</div>}
      {cf && cf.warnings.length > 0 && (
        <div style={{ background: "#453a10", border: "1px solid #854d0e", color: "#fde68a", padding: "10px 14px", borderRadius: 8, marginBottom: 16, fontSize: 13 }}>
          {cf.warnings.map((w, i) => <div key={i}>⚠ {w}</div>)}
        </div>
      )}

      {cf && (
        <>
          <div style={{ display: "grid", gridTemplateColumns: "repeat(4, minmax(180px, 1fr))", gap: 16, marginBottom: noTax || cf.tax_items === 0 ? 24 : 12 }}>
            <div style={kpi}>
              <div style={kpiLabel}>Приход</div>
              <div style={{ ...kpiValue, color: "#4ade80" }}><Amt a={cf.income_total} hide={hide} /> {sym(cf.disp_currency)}</div>
            </div>
            <div style={kpi}>
              <div style={kpiLabel}>Пассивный доход</div>
              <div style={{ ...kpiValue, color: "#60a5fa" }}><Amt a={cf.passive_total} hide={hide} /> {sym(cf.disp_currency)}</div>
            </div>
            <div style={kpi}>
              <div style={kpiLabel}>Расход</div>
              <div style={{ ...kpiValue, color: "#f87171" }}><Amt a={cf.expense_total} hide={hide} /> {sym(cf.disp_currency)}</div>
            </div>
            <div style={kpi}>
              <div style={kpiLabel}>Чистый поток</div>
              <div style={{ ...kpiValue, color: hide ? "#e5e7eb" : totalCls(cf.net) }}>{hide ? `•••• ${sym(cf.disp_currency)}` : <><Amt a={cf.net} hide={false} /> {sym(cf.disp_currency)}</>}</div>
            </div>
          </div>

          {cf.tax_items > 0 && (
            <p style={{ fontSize: 12, color: "#9ca3af", margin: "0 0 24px" }}>
              {noTax
                ? <>исключено по налоговой категории: {cf.tax_items} {plural(cf.tax_items)} на <Amt a={cf.tax_total} hide={hide} /> {sym(cf.disp_currency)} в месяц</>
                : <>в плане учтены налоги: {cf.tax_items} {plural(cf.tax_items)} на <Amt a={cf.tax_total} hide={hide} /> {sym(cf.disp_currency)} в месяц — можно снять галкой «исключить налоги»</>}
            </p>
          )}

          <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 24 }}>
            <div>
              <div style={card}>
                <h3 style={{ fontSize: 16, color: "#4ade80", margin: "0 0 8px" }}>Доходы</h3>
                {cf.incomes.length === 0 && <div style={{ color: "#6b7280", fontSize: 13, padding: "8px 0" }}>Нет активных расписаний прихода</div>}
                {cf.incomes.map((i, k) => <ItemRow key={k} i={i} hide={hide} disp={cf.disp_currency} />)}
              </div>
              <div style={{ ...card, marginTop: 16 }}>
                <h3 style={{ fontSize: 16, color: "#60a5fa", margin: "0 0 8px" }}>Пассивный доход (вклады)</h3>
                <div style={{ ...rowMeta, marginBottom: 8 }}>
                  накоплено за {cf.month_from.slice(3, 5)}.{cf.month_from.slice(0, 4)} · серым — теоретические начисления, выплата в этом месяце не придёт
                </div>
                {cf.passive.length === 0 && <div style={{ color: "#6b7280", fontSize: 13, padding: "8px 0" }}>Нет открытых вкладов с начислениями</div>}
                {cf.passive.map((i, k) => <ItemRow key={k} i={i} hide={hide} disp={cf.disp_currency} />)}
              </div>
            </div>
            <div>
              <div style={card}>
                <h3 style={{ fontSize: 16, color: "#f87171", margin: "0 0 8px" }}>Расходы и обязательства</h3>
                {cf.expenses.length === 0 && <div style={{ color: "#6b7280", fontSize: 13, padding: "8px 0" }}>Нет активных расписаний расхода и кредитов</div>}
                {cf.expenses.map((i, k) => <ItemRow key={k} i={i} hide={hide} disp={cf.disp_currency} />)}
              </div>
            </div>
          </div>
        </>
      )}
    </div>
  );
}

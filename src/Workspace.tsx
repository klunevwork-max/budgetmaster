import { CashFlowTab } from "./CashFlowTab";
import { LoansTab } from "./LoansTab";
import { DepositsTab } from "./DepositsTab";
import { OperationsTab } from "./OperationsTab";
import { AccountsNewTab } from "./AccountsNewTab";
import ReportNewTab from "./ReportNewTab";
import { SnapshotsMatrixTab } from "./SnapshotsMatrix";
import { useCallback, useEffect, useRef, useState, ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { CurrentTab, LinesTab, Snapshots } from "./Balances";
import { BalancesNewTab } from "./BalancesNew";
import ReportTab from "./ReportTab";
import { DateText, DeleteButton, bar, cell, today } from "./ui";


type Category = { id: number; name: string; type: string; is_interest: boolean; is_tax: boolean };

function Categories() {
  const [rows, setRows] = useState<Category[]>([]);
  const [name, setName] = useState("");
  const [type, setType] = useState("expense");
  const [isInterest, setIsInterest] = useState(false);
  const [isTax, setIsTax] = useState(false);
  const [msg, setMsg] = useState("");

  const load = useCallback(async () => {
    setRows(await invoke<Category[]>("list_categories"));
  }, []);
  useEffect(() => { load().catch((e) => setMsg(String(e))); }, [load]);

  async function act(fn: () => Promise<unknown>) {
    setMsg("");
    try { await fn(); await load(); } catch (e) { setMsg(String(e)); }
  }

  return (
    <div>
      <h3>Категории</h3>
      {msg && <p style={{ color: "#b00" }}>{msg}</p>}
      <div style={bar}>
        <input placeholder="Название" value={name} onChange={(e) => setName(e.target.value)} />
        <select value={type} onChange={(e) => setType(e.target.value)}>
          <option value="expense">Расход</option>
          <option value="income">Доход</option>
        </select>
        <label><input type="checkbox" checked={isInterest} onChange={(e) => setIsInterest(e.target.checked)} /> «проценты»</label>
        <label><input type="checkbox" checked={isTax} onChange={(e) => setIsTax(e.target.checked)} /> «налог»</label>
        <button onClick={() => act(async () => { await invoke("add_category", { name, catType: type, isInterest, isTax }); setName(""); })}>Добавить</button>
      </div>
      <table style={{ borderCollapse: "collapse" }}>
        <thead><tr><th style={cell}>Название</th><th style={cell}>Тип</th><th style={cell}>«Проценты»</th><th style={cell}>«Налог»</th><th style={cell}></th></tr></thead>
        <tbody>
          {rows.map((c) => (
            <tr key={c.id}>
              <td style={cell}>{c.name}</td>
              <td style={cell}>{c.type === "income" ? "Доход" : "Расход"}</td>
              <td style={cell}>
                <input
                  type="checkbox"
                  checked={c.is_interest}
                  onChange={(e) => act(() => invoke("update_category", { id: c.id, name: c.name, catType: c.type, isInterest: e.target.checked, isTax: c.is_tax }))}
                />
              </td>
              <td style={cell}>
                <input
                  type="checkbox"
                  checked={c.is_tax}
                  onChange={(e) => act(() => invoke("update_category", { id: c.id, name: c.name, catType: c.type, isInterest: c.is_interest, isTax: e.target.checked }))}
                />
              </td>
              <td style={cell}><DeleteButton onConfirm={() => act(() => invoke("delete_category", { id: c.id }))} /></td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

const stickyTabs = {
  position: "sticky" as const, top: 60, zIndex: 15, background: "#fff",
  marginLeft: -24, marginRight: -24, padding: "8px 24px", borderBottom: "1px solid #e5e7eb",
  display: "flex", alignItems: "center", justifyContent: "space-between", flexWrap: "wrap" as const, gap: 8
};

type Tab = "cashflow" | "loans" | "deposits" | "accounts_new" | "rep_new" | "matrix_input" | "cur" | "cur_new" | "rep" | "snap" | "lines" | "ops" | "cats" | "rates";

const ALL_TABS: Record<Tab, string> = {
  cashflow: "Денежный поток",
  loans: "Кредиты",
  deposits: "Депозиты",
  cur: "Актуальные балансы",
  matrix_input: "Ввод (Матрица)",
  cur_new: "Балансы (новый дизайн)",
  rep: "Отчёт",
  rep_new: "Отчёт (новый)",
  snap: "Ввод позиций",
  lines: "Счета и банки",
  accounts_new: "Счета и банки (новый)",
  ops: "Операции",
  cats: "Категории",
  rates: "Курсы валют",
};

type RateRow = {
  resolved_for_date: string;
  currency: string;
  rate_scaled: number;
  source_date: string;
  source: string;
};
type RateRefresh = { requested: number; fetched: number; failed: string[]; offline: boolean; skipped: boolean };

function daysAgo(n: number): string {
  const d = new Date();
  d.setDate(d.getDate() - n);
  return d.toLocaleDateString("sv-SE");
}

const rInput = { padding: "6px 10px", borderRadius: 6, border: "1px solid #4b5563", background: "#1f2937", color: "#f3f4f6", fontSize: 14 };
const rLabel = { fontSize: 12, color: "#9ca3af", display: "flex", flexDirection: "column" as const, gap: 4 };
const rBtn = { padding: "6px 14px", borderRadius: 6, border: "none", background: "#2563eb", color: "#fff", cursor: "pointer", fontSize: 14 };
const rTh = { padding: "8px 10px", textAlign: "left" as const, color: "#9ca3af", fontWeight: 600, fontSize: 12, borderBottom: "1px solid #374151", position: "sticky" as const, top: 0, background: "#111827" };
const rThR = { ...rTh, textAlign: "right" as const };
const rTd = { padding: "8px 10px", fontSize: 13, borderBottom: "1px solid #1f2937" };
const rTdR = { ...rTd, textAlign: "right" as const, fontVariantNumeric: "tabular-nums" as const };

const RATES_WINDOWS: [string, number | null][] = [
  ["7 дней", 7], ["30 дней", 30], ["45 дней", 45], ["90 дней", 90], ["365 дней", 365], ["всё", null],
];

function RatesTab() {
  const [rows, setRows] = useState<RateRow[]>([]);
  const [msg, setMsg] = useState("");
  const [note, setNote] = useState("");
  const [loading, setLoading] = useState(false);
  const [from, setFrom] = useState(daysAgo(30));
  const [to, setTo] = useState(today());
  const [daysWin, setDaysWin] = useState<number | null>(45); // фильтр показа, по умолчанию 45 дней назад
  const [prog, setProg] = useState("");
  const unlisten = useRef<UnlistenFn | null>(null);

  const load = useCallback(async () => {
    setRows(await invoke<RateRow[]>("list_exchange_rates"));
  }, []);

  useEffect(() => {
    load().catch((e) => setMsg(String(e)));
  }, [load]);

  async function handleFetchRange() {
    setMsg(""); setNote(""); setProg(""); setLoading(true);
    try {
      unlisten.current = await listen<{ done: number; total: number }>("rates-progress", (e) => {
        setProg(`${e.payload.done}/${e.payload.total}`);
      });
      const r = await invoke<RateRefresh>("fetch_rates_range", { dateFrom: from, dateTo: to });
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
  const grouped: Record<string, Record<string, { v: number; approx: boolean }>> = {};
  for (const r of rows) {
    if (cutoff && r.resolved_for_date < cutoff) continue;
    (grouped[r.resolved_for_date] ??= {})[r.currency] = {
      v: r.rate_scaled / 1_000_000,
      approx: r.source !== "nbrk" || r.source_date !== r.resolved_for_date,
    };
  }
  const dates = Object.keys(grouped).sort().reverse();
  const fmt = (c: string, d: string) => {
    const x = grouped[d][c];
    return x ? x.v.toFixed(4) + (x.approx ? " *" : "") : "—";
  };

  return (
    <div style={{ padding: "24px", color: "#e5e7eb" }}>
      <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", marginBottom: 16, gap: 12, flexWrap: "wrap" }}>
        <h3 style={{ margin: 0, fontSize: 20 }}>Курсы валют (НБРК)</h3>
        <div style={{ display: "flex", gap: 10, alignItems: "end", flexWrap: "wrap" }}>
          <label style={rLabel}>Показать
            <select style={rInput} value={RATES_WINDOWS.findIndex(([, w]) => w === daysWin)} onChange={(e) => setDaysWin(RATES_WINDOWS[Number(e.target.value)][1] ?? null)}>
              {RATES_WINDOWS.map(([label], i) => <option key={label} value={i}>{label}</option>)}
            </select>
          </label>
          <label style={rLabel}>Загрузка с
            <DateText value={from} onChange={setFrom} style={rInput} />
          </label>
          <label style={rLabel}>по
            <DateText value={to} onChange={setTo} style={rInput} />
          </label>
          <button style={{ ...rBtn, opacity: loading ? 0.6 : 1 }} onClick={handleFetchRange} disabled={loading}>
            {loading ? `Загрузка… ${prog}` : "Загрузить за период"}
          </button>
        </div>
      </div>

      {msg && <p style={{ color: "#f87171", fontSize: 13 }}>{msg}</p>}
      {note && <p style={{ color: "#34d399", fontSize: 13 }}>{note}</p>}

      <div style={{ background: "#111827", border: "1px solid #374151", borderRadius: 12, overflow: "auto", maxHeight: "65vh" }}>
        <table style={{ width: "100%", borderCollapse: "collapse" }}>
          <thead>
            <tr>
              <th style={rTh}>Дата</th>
              <th style={rThR}>USD</th>
              <th style={rThR}>EUR</th>
              <th style={rThR}>RUB</th>
            </tr>
          </thead>
          <tbody>
            {dates.map((d) => (
              <tr key={d}>
                <td style={rTd}>{d}</td>
                <td style={rTdR}>{fmt("USD", d)}</td>
                <td style={rTdR}>{fmt("EUR", d)}</td>
                <td style={rTdR}>{fmt("RUB", d)}</td>
              </tr>
            ))}
            {dates.length === 0 && (
              <tr><td colSpan={4} style={{ ...rTd, textAlign: "center", color: "#6b7280", padding: 20 }}>
                {cutoff ? "Нет курсов в выбранном окне — расширьте фильтр или загрузите за период." : "Нет сохранённых курсов."}
              </td></tr>
            )}
          </tbody>
        </table>
      </div>
      <p style={{ fontSize: 11, color: "#6b7280", marginTop: 8 }}>
        * — на эту дату курса НБРК не было (выходной/праздник), показан ближайший предыдущий. Период загрузки — до 400 дней за раз.
      </p>
    </div>
  );
}

export default function Main({ 
  externalSettingsOpen, 
  setExternalSettingsOpen, 
  authSettingsContent 
}: { 
  externalSettingsOpen: boolean; 
  setExternalSettingsOpen: (v: boolean) => void;
  authSettingsContent?: ReactNode;
}) {
  const DEFAULT_ORDER: Tab[] = ["cashflow", "loans", "deposits", "cur", "matrix_input", "cur_new", "rep", "rep_new", "snap", "lines", "accounts_new", "ops", "cats", "rates"];
  
  const [tabOrder, setTabOrder] = useState<Tab[]>(() => {
    try {
      const saved = localStorage.getItem("budgetmaster_tab_order");
      if (saved) {
        const parsed = JSON.parse(saved) as Tab[];
        if (Array.isArray(parsed) && parsed.length > 0) {
          const missing = DEFAULT_ORDER.filter(t => !parsed.includes(t));
          return [...parsed, ...missing];
        }
      }
    } catch {}
    return DEFAULT_ORDER;
  });

  const [visibleTabs, setVisibleTabs] = useState<Record<Tab, boolean>>(() => {
    try {
      const saved = localStorage.getItem("budgetmaster_visible_tabs");
      if (saved) {
        return JSON.parse(saved);
      }
    } catch {}
    const def: Record<string, boolean> = {};
    DEFAULT_ORDER.forEach(t => def[t] = true);
    return def as Record<Tab, boolean>;
  });

  const activeTabs = tabOrder.filter(t => visibleTabs[t] !== false);
  const [tab, setTab] = useState<Tab>(() => activeTabs[0] || "cur");
  const [hide, setHide] = useState(false);

  useEffect(() => {
    if (!activeTabs.includes(tab) && activeTabs.length > 0) {
      setTab(activeTabs[0]);
    }
  }, [activeTabs, tab]);

  // При старте дозаполняем проводки по расписаниям, у которых прошла дата.
  useEffect(() => {
    invoke<number>("generate_due_operations").catch(() => { /* не критично */ });
  }, []);

  function saveConfig(newOrder: Tab[], newVis: Record<Tab, boolean>) {
    setTabOrder(newOrder);
    setVisibleTabs(newVis);
    localStorage.setItem("budgetmaster_tab_order", JSON.stringify(newOrder));
    localStorage.setItem("budgetmaster_visible_tabs", JSON.stringify(newVis));
  }

  function moveTab(index: number, direction: -1 | 1) {
    const newIdx = index + direction;
    if (newIdx < 0 || newIdx >= tabOrder.length) return;
    const copy = [...tabOrder];
    const temp = copy[index];
    copy[index] = copy[newIdx];
    copy[newIdx] = temp;
    saveConfig(copy, visibleTabs);
  }

  return (
    <div style={{ marginBottom: 24 }}>
      <div style={stickyTabs}>
        <div style={{ display: "flex", gap: 6, flexWrap: "wrap", alignItems: "center" }}>
          {activeTabs.map((k) => (
            <button 
              key={k} 
              disabled={tab === k} 
              onClick={() => setTab(k)}
              style={{
                padding: "6px 12px",
                borderRadius: 6,
                border: tab === k ? "1px solid #2563eb" : "1px solid #d1d5db",
                background: tab === k ? "#2563eb" : "#f9fafb",
                color: tab === k ? "#fff" : "#374151",
                cursor: tab === k ? "default" : "pointer",
                fontWeight: tab === k ? 500 : 400
              }}
            >
              {ALL_TABS[k]}
            </button>
          ))}
        </div>
        <div style={{ display: "flex", gap: 8, alignItems: "center" }}>
          <button onClick={() => setHide(!hide)} style={{ padding: "6px 12px", borderRadius: 6, border: "1px solid #d1d5db", background: "#fff", cursor: "pointer" }}>
            {hide ? "Показать суммы" : "Скрыть суммы"}
          </button>
        </div>
      </div>

      {externalSettingsOpen && (
        <div style={{ background: "#fff", border: "1px solid #e5e7eb", borderRadius: 12, padding: 20, marginBottom: 20, boxShadow: "0 10px 15px -3px rgba(0,0,0,0.1)" }}>
          <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", marginBottom: 16 }}>
            <h3 style={{ margin: 0, fontSize: 18 }}>Настройки</h3>
            <button onClick={() => setExternalSettingsOpen(false)} style={{ background: "none", border: "none", fontSize: 18, cursor: "pointer" }}>✕</button>
          </div>

          {/* Настройки безопасности аккаунта и пароля */}
          {authSettingsContent}

          {/* Настройки вкладок */}
          <div>
            <h4 style={{ margin: "0 0 12px 0", fontSize: 16 }}>Видимость и порядок вкладок</h4>
            <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
              {tabOrder.map((t, idx) => (
                <div key={t} style={{ display: "flex", alignItems: "center", justifyContent: "space-between", padding: "8px 12px", background: "#f9fafb", borderRadius: 8, border: "1px solid #e5e7eb" }}>
                  <label style={{ display: "flex", alignItems: "center", gap: 10, cursor: "pointer", fontWeight: 500 }}>
                    <input
                      type="checkbox"
                      checked={visibleTabs[t] !== false}
                      onChange={(e) => {
                        const updated = { ...visibleTabs, [t]: e.target.checked };
                        saveConfig(tabOrder, updated);
                      }}
                    />
                    {ALL_TABS[t]}
                  </label>
                  <div style={{ display: "flex", gap: 4 }}>
                    <button disabled={idx === 0} onClick={() => moveTab(idx, -1)} style={{ padding: "2px 8px", cursor: idx === 0 ? "not-allowed" : "pointer" }}>▲</button>
                    <button disabled={idx === tabOrder.length - 1} onClick={() => moveTab(idx, 1)} style={{ padding: "2px 8px", cursor: idx === tabOrder.length - 1 ? "not-allowed" : "pointer" }}>▼</button>
                  </div>
                </div>
              ))}
            </div>
          </div>
        </div>
      )}

      {tab === "cur" && <CurrentTab hide={hide} />}
      {tab === "cur_new" && <BalancesNewTab hide={hide} />}
      {tab === "rep" && <ReportTab hide={hide} />}
      {tab === "rep_new" && <ReportNewTab hide={hide} />}
      {tab === "snap" && <Snapshots hide={hide} />}
      {tab === "lines" && <LinesTab />}
      {tab === "accounts_new" && <AccountsNewTab />}
      {tab === "ops" && <OperationsTab hide={hide} />}
      {tab === "cats" && <Categories />}
      {tab === "rates" && <RatesTab />}
      {tab === "matrix_input" && <SnapshotsMatrixTab hide={hide} />}

      {tab === "cashflow" && <CashFlowTab hide={hide} />}
      {tab === "loans" && <LoansTab />}
      {tab === "deposits" && <DepositsTab />}
    </div>
  );
}

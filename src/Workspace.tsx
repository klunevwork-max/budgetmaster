import { CashFlowTab } from "./CashFlowTab";
import { LoansTab } from "./LoansTab";
import { DepositsTab } from "./DepositsTab";
import { OperationsTab } from "./OperationsTab";
import { AccountsNewTab } from "./AccountsNewTab";
import ReportNewTab from "./ReportNewTab";
import { SnapshotsMatrixTab } from "./SnapshotsMatrix";
import { useCallback, useEffect, useState, ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { CurrentTab, LinesTab, Snapshots } from "./Balances";
import { BalancesNewTab } from "./BalancesNew";
import { RatesTab } from "./RatesTab";
import ReportTab from "./ReportTab";
import { DeleteButton, bar, cell } from "./ui";


type Category = { id: number; name: string; type: string };

function Categories() {
  const [rows, setRows] = useState<Category[]>([]);
  const [name, setName] = useState("");
  const [type, setType] = useState("expense");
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
        <button onClick={() => act(async () => { await invoke("add_category", { name, catType: type }); setName(""); })}>Добавить</button>
      </div>
      <p style={{ fontSize: 12, color: "#6b7280", margin: "4px 0 10px" }}>
        Категория с названием «Налог» (или «Налоги», «Налоговый…») в отчёте считается налоговой:
        исключается вместе с налогами, если соответствующий фильтр включён.
      </p>
      <table style={{ borderCollapse: "collapse" }}>
        <thead><tr><th style={cell}>Название</th><th style={cell}>Тип</th><th style={cell}></th></tr></thead>
        <tbody>
          {rows.map((c) => (
            <tr key={c.id}>
              <td style={cell}>{c.name}</td>
              <td style={cell}>{c.type === "income" ? "Доход" : "Расход"}</td>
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

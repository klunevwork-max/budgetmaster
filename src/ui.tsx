import { useEffect, useLayoutEffect, useRef, useState } from "react";

export const RED = "#c00";
export const DRAFT_BG = "#fff1a8";
export const today = () => new Date().toLocaleDateString("sv-SE");
export const cell = { padding: "4px 8px", borderBottom: "1px solid #ddd", textAlign: "left" as const };
export const cellR = { padding: "4px 8px", borderBottom: "1px solid #ddd", textAlign: "right" as const, whiteSpace: "nowrap" as const };
export const bar = { display: "flex", gap: 8, flexWrap: "wrap" as const, marginBottom: 12, alignItems: "center" };

/** "123 000.50" -> "123 000" (до целых, банковское округление; копейки в базе остаются). */
export function whole(a: string): string {
  const s = a.replace(/[\s\u00a0]/g, "");
  const m = /^(-?)(\d+)(?:\.(\d+))?$/.exec(s);
  if (!m) return a;
  let n = BigInt(m[2]);
  const f = Number((m[3] ?? "").padEnd(2, "0").slice(0, 2));
  const up = f > 50 || (f === 50 && n % BigInt(2) === BigInt(1));
  if (up) n = n + BigInt(1);
  const digits = n.toString().replace(/\B(?=(\d{3})+(?!\d))/g, "\u00a0");
  return (m[1] === "-" && n !== BigInt(0) ? "-" : "") + digits;
}

/** Ввод целой суммы с пробелами по тысячам. Дробная часть (1–2 знака после . или ,) отбрасывается. */
export function formatInput(raw: string): string {
  let t = raw.replace(/[\s\u00a0]/g, "");
  const neg = t.startsWith("-");
  t = t.replace(/-/g, "").replace(/[.,]\d{0,2}$/, "").replace(/\D/g, "");
  t = t.replace(/^0+(?=\d)/, "").replace(/\B(?=(\d{3})+(?!\d))/g, "\u00a0");
  return (neg ? "-" : "") + t;
}

/** Курсор в отформатированной сумме: сохраняем то же число цифр до курсора.
 *  `raw`/`caretIn` — строка и курсор до форматирования, `out` — после. */
export function caretForFormatted(raw: string, caretIn: number, out: string): number {
  const digits = raw.slice(0, caretIn).replace(/\D/g, "").length;
  let pos = 0, seen = 0;
  for (const ch of out) {
    if (seen === digits) break;
    if (ch >= "0" && ch <= "9") seen++;
    pos++;
  }
  if (pos < out.length && out[pos] === "\u00a0") pos++; // не ставить курсор сразу перед разделителем тысяч
  return pos;
}

const SEP = "\u00a0";

export function AmountInput(props: {
  value: string;
  onChange: (v: string) => void;
  placeholder?: string;
  style?: React.CSSProperties;
  className?: string;
  autoFocus?: boolean;
  disabled?: boolean;
  title?: string;
  onKeyDown?: (e: React.KeyboardEvent<HTMLInputElement>) => void;
}) {
  const ref = useRef<HTMLInputElement>(null);
  const latest = useRef(props);
  latest.current = props;
  // каретку ставим и на коммитах: React (восстановление controlled-состояния)
  // может переставить значение после нашего обработчика
  const want = useRef<{ text: string; pos: number } | null>(null);

  useLayoutEffect(() => {
    const el = ref.current, w = want.current;
    if (!el || !w) return;
    if (el.value !== w.text) { want.current = null; return; }
    if (el.selectionStart !== w.pos) el.setSelectionRange(w.pos, w.pos);
  });

  // поле могут открыть с уже заполненной суммой (редактирование строки):
  // при автофокусе карета уходит в начало — переносим в конец
  useEffect(() => {
    const el = ref.current;
    if (el && el.value && document.activeElement === el) el.setSelectionRange(el.value.length, el.value.length);
  }, []);

  // Правки делаем сами на beforeinput с preventDefault: так движок (WebKit
  // восстанавливает своё выделение после input, Blink — после коммита React)
  // вообще не успевает утащить курсор в начало.
  useEffect(() => {
    const el = ref.current;
    if (!el) return;

    const commit = (next: string, caretIn: number) => {
      const out = formatInput(next);
      const pos = caretForFormatted(next, caretIn, out);
      el.value = out;
      el.setSelectionRange(pos, pos);
      want.current = { text: out, pos };
      latest.current.onChange(out);
    };

    const onBeforeInput = (e: Event) => {
      const ev = e as InputEvent;
      const v = el.value;
      const s0 = el.selectionStart ?? v.length;
      const e0 = el.selectionEnd ?? s0;
      const typed = ev.data ?? "";
      switch (ev.inputType) {
        case "insertText":
        case "insertFromPaste":
        case "insertFromDrop":
          if (!/^[\d\s.,\u00a0-]*$/.test(typed)) return; // экранные клавиатуры и пр. — пусть как есть
          ev.preventDefault();
          commit(v.slice(0, s0) + typed + v.slice(e0), s0 + typed.length);
          return;
        case "deleteByCut":
          ev.preventDefault();
          commit(v.slice(0, s0) + v.slice(e0), s0);
          return;
        case "deleteContentBackward":
        case "deleteWordBackward":
        case "deleteContentForward":
        case "deleteWordForward": {
          if (s0 !== e0) { ev.preventDefault(); commit(v.slice(0, s0) + v.slice(e0), s0); return; }
          let a = s0, b = e0;
          const back = ev.inputType.endsWith("Backward");
          const step = back ? -1 : 1;
          while (v[a] === SEP) a += step; // разделитель не удаляем — он «воздух»
          if (back) a = Math.max(0, a - 1);
          else b = Math.min(v.length, b + 1);
          ev.preventDefault();
          commit(v.slice(0, a) + v.slice(b), a);
          return;
        }
        default: // IME, автозаполнение, отмена/повтор — отдаём движку, переформируем в onChange
      }
    };

    const onBlur = () => { want.current = null; };
    const onMove = () => { want.current = null; };

    el.addEventListener("beforeinput", onBeforeInput);
    el.addEventListener("blur", onBlur);
    el.addEventListener("pointerdown", onMove);
    el.addEventListener("keyup", onMove);
    return () => {
      el.removeEventListener("beforeinput", onBeforeInput);
      el.removeEventListener("blur", onBlur);
      el.removeEventListener("pointerdown", onMove);
      el.removeEventListener("keyup", onMove);
    };
  }, []);

  return (
    <input
      ref={ref}
      inputMode="numeric"
      placeholder={props.placeholder ?? "Сумма"}
      value={props.value}
      autoFocus={props.autoFocus}
      disabled={props.disabled}
      title={props.title}
      className={props.className}
      onKeyDown={props.onKeyDown}
      onChange={(e) => {
        // резервный путь: IME, автозаполнение, вставка из меню — то, что не
        // перехвачено beforeinput. Каретку тут не угадываем: ставим в конец.
        const el = e.currentTarget;
        const out = formatInput(el.value);
        if (out !== el.value) {
          el.value = out;
          el.setSelectionRange(out.length, out.length);
          want.current = { text: out, pos: out.length };
        }
        props.onChange(out);
      }}
      style={{ textAlign: "right", ...props.style }}
    />
  );
}

//** Ставка из базисных пунктов в человекочитаемый вид: 1450 -> "14,5", 1200 -> "12", 1455 -> "14,55". */
export function formatPct(bp: number): string {
  const v = bp / 100;
  return (Number.isInteger(v) ? String(v) : v.toFixed(2).replace(/0+$/, "").replace(/\.$/, "")).replace(".", ",");
}

/** Ввод ставки: цифры и одна запятая, до двух знаков после неё: "14,5", "12", "0,01". */
export function formatRateInput(raw: string): string {
  let t = raw.replace(/[.,]/g, ",").replace(/,{2,}/g, ",").replace(/[^\d,]/g, "");
  const i = t.indexOf(",");
  if (i >= 0) t = t.slice(0, i + 1) + t.slice(i + 1).replace(/,/g, "").slice(0, 2);
  return t;
}

/** Ставка из поля ("14,5" / "14.5") -> базисные пункты; пусто или мусор -> 0. */
export function parseRateBps(v: string): number {
  const n = Number.parseFloat(v.replace(",", "."));
  return Number.isFinite(n) ? Math.round(n * 100) : 0;
}

/** Сумма без копеек: отрицательные красным; при скрытии суммы цвет не показывается. */
export function Amt({ a, hide, neg }: { a: string; hide: boolean; neg?: boolean }) {
  if (hide) return <span>••••</span>;
  const t = whole(a);
  const isNeg = neg ?? t.startsWith("-");
  return <span style={{ color: isNeg ? RED : undefined }}>{t}</span>;
}

export function DeleteButton({ onConfirm, text }: { onConfirm: () => void; text?: string }) {
  const [armed, setArmed] = useState(false);
  return armed ? (
    <>
      <button onClick={() => { setArmed(false); onConfirm(); }}>Точно?</button>
      <button onClick={() => setArmed(false)}>Нет</button>
    </>
  ) : (
    <button onClick={() => setArmed(true)}>{text ?? "Удалить"}</button>
  );
}

/** ISO ("2026-05-01") <-> "01.05.2026". */
export function isoToUi(iso: string): string {
  return iso ? `${iso.slice(8, 10)}.${iso.slice(5, 7)}.${iso.slice(0, 4)}` : "";
}
/// "01.05.2026" / "1.5.2026" -> "2026-05-01"; невалидно -> null.
export function uiToIso(ui: string): string | null {
  const m = /^(\d{1,2})\.(\d{1,2})\.(\d{4})$/.exec(ui.trim());
  if (!m) return null;
  const dd = +m[1], mm = +m[2], yyyy = +m[3];
  const dt = new Date(yyyy, mm - 1, dd);
  if (mm > 12 || dd > 31 || yyyy < 1900 || yyyy > 2999) return null;
  if (dt.getFullYear() !== yyyy || dt.getMonth() !== mm - 1 || dt.getDate() !== dd) return null;
  return `${m[3]}-${m[2].padStart(2, "0")}-${m[1].padStart(2, "0")}`;
}

/**
 * Поле даты: ручной ввод ДД.ММ.ГГГГ (точки расставляются сами) + встроенный
 * календарь по кнопке 📅. Родный input[type=date] в WebView не даёт вводить
 * дату с клавиатуры, поэтому календарь свой. Сохранение — по Enter, клику вне
 * поля или выбору в календаре; невалидный ввод откатывается, пустое поле —
 * очищает значение (удобно для фильтров).
 */
const MONTHS = ["Январь","Февраль","Март","Апрель","Май","Июнь","Июль","Август","Сентябрь","Октябрь","Ноябрь","Декабрь"];

export function DateText(props: { value: string; onChange: (iso: string) => void; style?: React.CSSProperties; disabled?: boolean }) {
  const [text, setText] = useState(() => isoToUi(props.value));
  const [open, setOpen] = useState(false);
  const [view, setView] = useState<[number, number]>(() => {
    const m = /^(\d{4})-(\d{2})-\d{2}$/.exec(props.value);
    return m ? [Number(m[1]), Number(m[2])] : [new Date().getFullYear(), new Date().getMonth() + 1];
  });
  const root = useRef<HTMLSpanElement>(null);
  const [flip, setFlip] = useState<{ x: boolean; up: boolean }>({ x: false, up: false });
  // прямоугольник поля на момент открытия: календарь рендерится position:fixed,
  // чтобы его не обрезали карточки с overflow:hidden (например, шапка отчёта)
  const [anchor, setAnchor] = useState<{ left: number; right: number; top: number; bottom: number } | null>(null);

  useEffect(() => { setText(isoToUi(props.value)); }, [props.value]);

  function commit() {
    if (!text.trim()) { props.onChange(""); return; } // пустое поле — сброс значения (фильтры)
    const iso = uiToIso(text);
    if (iso) { props.onChange(iso); setText(isoToUi(iso)); }
    else setText(isoToUi(props.value)); // мусор — откат к сохранённому
  }

  function pick(iso: string) {
    props.onChange(iso);
    setText(isoToUi(iso));
    setOpen(false);
  }

  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      if (root.current && !root.current.contains(e.target as Node)) { commit(); setOpen(false); }
    };
    const onKey = (e: KeyboardEvent) => { if (e.key === "Escape") setOpen(false); };
    // координаты fixed якоря устаревают при прокрутке — закрываем (как в нативных пикерах)
    const onScroll = () => setOpen(false);
    document.addEventListener("mousedown", onDown);
    document.addEventListener("keydown", onKey);
    window.addEventListener("scroll", onScroll, true);
    window.addEventListener("resize", onScroll);
    return () => {
      document.removeEventListener("mousedown", onDown);
      document.removeEventListener("keydown", onKey);
      window.removeEventListener("scroll", onScroll, true);
      window.removeEventListener("resize", onScroll);
    };
  });

  function shift(delta: number) {
    let [y, m] = view;
    m += delta;
    while (m < 1) { m += 12; y -= 1; }
    while (m > 12) { m -= 12; y += 1; }
    setView([y, m]);
  }

  function toggleOpen() {
    if (!open) {
      const m = /^(\d{4})-(\d{2})-\d{2}$/.exec(props.value);
      if (m) setView([Number(m[1]), Number(m[2])]);
      const r = root.current?.getBoundingClientRect();
      if (r) {
        setAnchor({ left: r.left, right: r.right, top: r.top, bottom: r.bottom });
        setFlip({ x: r.left + 256 > window.innerWidth, up: r.bottom + 280 > window.innerHeight });
      }
    }
    setOpen(!open);
  }

  const [vy, vm] = view;
  const offset = (new Date(vy, vm - 1, 1).getDay() + 6) % 7; // Пн=0
  const daysIn = new Date(vy, vm, 0).getDate();
  const todayIso = today();
  const navBtn = { background: "transparent", border: "none", color: "#e5e7eb", cursor: "pointer", fontSize: 16, padding: "2px 8px" };
  const preBtn = { padding: "4px 8px", borderRadius: 6, border: "1px solid #4b5563", background: "#1f2937", color: "#e5e7eb", cursor: "pointer", fontSize: 12 };

  return (
    <span ref={root} style={{ position: "relative", display: "inline-block", alignSelf: "flex-start" }}>
      <input
        style={{ ...props.style, width: 128, paddingRight: 26, boxSizing: "border-box" }}
        disabled={props.disabled}
        inputMode="numeric"
        placeholder="ДД.ММ.ГГГГ"
        value={text}
        onChange={(e) => {
          const d = e.target.value.replace(/\D/g, "").slice(0, 8);
          let out = d;
          if (d.length > 2) out = `${d.slice(0, 2)}.${d.slice(2)}`;
          if (d.length > 4) out = `${d.slice(0, 2)}.${d.slice(2, 4)}.${d.slice(4)}`;
          setText(out);
        }}
        onBlur={commit}
        onKeyDown={(e) => {
          if (e.key !== "Enter") return;
          commit();
          const iso = uiToIso(text);
          if (iso) { const m = /^(\d{4})-(\d{2})-\d{2}$/.exec(iso)!; setView([Number(m[1]), Number(m[2])]); } // показать введённый месяц
          setOpen(false);
        }}
      />
      <button
        type="button"
        disabled={props.disabled}
        title="Выбрать в календаре"
        onClick={toggleOpen}
        style={{ position: "absolute", right: 3, top: "50%", transform: "translateY(-50%)", background: "transparent", border: "none", cursor: props.disabled ? "default" : "pointer", padding: 3, color: "#9ca3af", display: "flex", opacity: props.disabled ? 0.4 : 1 }}
      >
        <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round">
          <rect x="3" y="5" width="18" height="16" rx="2" />
          <path d="M8 3v4M16 3v4M3 10h18" />
        </svg>
      </button>
      {open && anchor && (
        <div style={{
          position: "fixed", zIndex: 100, width: 248,
          top: flip.up ? "auto" : anchor.bottom + 4, bottom: flip.up ? window.innerHeight - anchor.top + 4 : "auto",
          left: flip.x ? "auto" : anchor.left, right: flip.x ? window.innerWidth - anchor.right : "auto",
          background: "#111827", border: "1px solid #374151", borderRadius: 10, padding: 10, boxShadow: "0 8px 24px rgba(0,0,0,.45)", color: "#e5e7eb",
        }}>
          <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", marginBottom: 6 }}>
            <button type="button" style={navBtn} onClick={() => shift(-1)}>‹</button>
            <b style={{ fontSize: 13 }}>{MONTHS[vm - 1]} {vy}</b>
            <button type="button" style={navBtn} onClick={() => shift(1)}>›</button>
          </div>
          <div style={{ display: "grid", gridTemplateColumns: "repeat(7, 1fr)", gap: 2, marginBottom: 2 }}>
            {["Пн","Вт","Ср","Чт","Пт","Сб","Вс"].map((d) => <span key={d} style={{ textAlign: "center", fontSize: 10, color: "#6b7280", padding: "2px 0" }}>{d}</span>)}
          </div>
          <div style={{ display: "grid", gridTemplateColumns: "repeat(7, 1fr)", gap: 2 }}>
            {Array.from({ length: offset }, (_, i) => <span key={"e" + i} />)}
            {Array.from({ length: daysIn }, (_, i) => {
              const dd = i + 1;
              const iso = `${vy}-${String(vm).padStart(2, "0")}-${String(dd).padStart(2, "0")}`;
              const sel = iso === (uiToIso(text) ?? props.value);
              const cur = iso === todayIso;
              return (
                <button
                  type="button"
                  key={iso}
                  onClick={() => pick(iso)}
                  style={{
                    padding: "4px 0", fontSize: 12, borderRadius: 6, cursor: "pointer",
                    border: cur ? "1px solid #60a5fa" : "1px solid transparent",
                    background: sel ? "#2563eb" : "transparent",
                    color: sel ? "#fff" : cur ? "#93c5fd" : "#d1d5db",
                  }}
                >{dd}</button>
              );
            })}
          </div>
          <div style={{ display: "flex", gap: 4, flexWrap: "wrap", marginTop: 8, borderTop: "1px solid #1f2937", paddingTop: 8 }}>
            <button type="button" style={preBtn} onClick={() => pick(todayIso)}>Сегодня</button>
            <button type="button" style={preBtn} onClick={() => pick(`${vy}-${String(vm).padStart(2, "0")}-01`)}>1-е этог. мес.</button>
            <button type="button" style={preBtn} onClick={() => { const [ny, nm] = vm === 12 ? [vy + 1, 1] : [vy, vm + 1]; pick(`${ny}-${String(nm).padStart(2, "0")}-01`); }}>1-е след. мес.</button>
            <button type="button" style={{ ...preBtn, marginLeft: "auto" }} onClick={() => pick("")}>Очистить</button>
          </div>
        </div>
      )}
    </span>
  );
}

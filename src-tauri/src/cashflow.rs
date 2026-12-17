//! Страница «Денежный поток»: месячный план из регулярных расписаний (op_rules),
//! начислений по вкладам и платежей по кредитам. Все итоги — в KZT по курсу НБРК на дату.

use anyhow::{anyhow, Result};
use chrono::{Datelike, NaiveDate};
use rusqlite::Connection;
use serde::Serialize;
use std::collections::HashMap;
use tauri::State;

use crate::data::list_rules;
use crate::dates::validate_date;
use crate::deposits::{accrued_between, all_deposits, rate_pct_label, simulate};
use crate::loans::{all_loans, states_on};
use crate::money::{div_round_half_even, format_grouped};
use crate::rates::{self, SCALE};
use crate::{AppState, Session};

#[derive(Serialize)]
pub struct CfItem {
    /// "rule" | "deposit" | "loan"
    pub src: String,
    pub name: String,
    /// метка периодичности ("ежемесячно", "12% годовых", …)
    pub schedule: String,
    pub currency: String,
    /// ожидаемый месяц в родной валюте (группированная строка)
    pub native: String,
    /// ожидаемый месяц в KZT
    pub monthly_minor: i64,
    pub monthly: String,
    /// деньги придут именно в этом календарном месяце (иначе начисление показываем теоретическим)
    pub pays_this_month: bool,
    /// дата ближайшей выплаты/зачисления процентов (для вкладов)
    pub next_payout: Option<String>,
    /// окно, за которое посчитана сумма — для подсказки
    pub window_from: String,
    pub window_to: String,
}

#[derive(Serialize)]
pub struct CashFlow {
    pub as_of: String,
    /// текущий календарный месяц, за который считается план
    pub month_from: String,
    pub month_to: String,
    pub incomes: Vec<CfItem>,
    pub passive: Vec<CfItem>,
    pub expenses: Vec<CfItem>,
    pub income_total: String,
    pub passive_total: String,
    pub expense_total: String,
    pub net: String,
    /// налоги по расписаниям с категорией «Налог*»: сколько это в месяц и сколько строк.
    /// считается всегда, чтобы показать и при включённом, и при выключенном фильтре
    pub tax_total_minor: i64,
    pub tax_total: String,
    pub tax_items: usize,
    pub no_taxes: bool,
    /// валюта, в которую пересчитан план (KZT, RUB, USD или EUR)
    pub disp_currency: String,
    pub warnings: Vec<String>,
}

fn sched_label(rec: &str) -> String {
    match rec {
        "daily" => "ежедневно".into(),
        "weekly" => "еженедельно".into(),
        "monthly" => "ежемесячно".into(),
        "yearly" => "ежегодно".into(),
        _ => rec.into(),
    }
}

/// Валюты, в которые можно пересчитать план.
pub const DISP: [&str; 4] = ["KZT", "USD", "EUR", "RUB"];

/// Сумма `minor` в валюте `from` — в валюту `to` по курсу НБРК на дату.
/// Ошибка — готовый текст предупреждения о недостающем курсе.
fn to_disp(conn: &Connection, from: &str, minor: i64, to: &str, as_of: &str) -> Result<Result<i64, String>> {
    if from == to {
        return Ok(Ok(minor));
    }
    let (r_from, r_to) = (rates::lookup(conn, from, as_of)?, rates::lookup(conn, to, as_of)?);
    if r_from.is_none() || r_to.is_none() {
        let lack = if r_from.is_none() { format!("Нет курса {from}→KZT") } else { format!("Нет курса KZT→{to}") };
        return Ok(Err(lack));
    }
    let (r_from, r_to) = (r_from.unwrap(), r_to.unwrap());
    // оба курса — KZT за единицу валюты, значит пересчёт — отношение курсов
    let v = div_round_half_even(minor as i128 * r_from.rate_scaled as i128, r_to.rate_scaled as i128);
    Ok(Ok(i64::try_from(v).unwrap_or(i64::MAX)))
}

/// Месячный эквивалент суммы `minor`, выдаваемой с периодичностью `rec`.
fn monthly_equiv(minor: i64, rec: &str) -> i64 {
    let m = minor as i128;
    let v = match rec {
        "daily" => div_round_half_even(m * 365, 12),
        "weekly" => div_round_half_even(m * 52, 12),
        "yearly" => div_round_half_even(m, 12),
        _ => m,
    };
    i64::try_from(v).unwrap_or(minor)
}

fn parse(d: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()
}

/// Текущий календарный месяц как окно `[первое числа; первое следующего)`.
fn month_window(d: NaiveDate) -> (NaiveDate, NaiveDate) {
    let from = NaiveDate::from_ymd_opt(d.year(), d.month(), 1).unwrap_or(d);
    let (y, m) = if d.month() == 12 { (d.year() + 1, 1u32) } else { (d.year(), d.month() + 1) };
    let to = NaiveDate::from_ymd_opt(y, m, 1).unwrap_or(from);
    (from, to)
}

fn iso(d: NaiveDate) -> String {
    d.format("%Y-%m-%d").to_string()
}

pub fn build(conn: &Connection, as_of: &str, no_taxes: bool, disp: &str) -> Result<CashFlow> {
    validate_date(as_of)?;
    if !DISP.contains(&disp) {
        return Err(anyhow!("Валюта отображения: {}", DISP.join(", ")));
    }
    let today = parse(as_of).ok_or_else(|| anyhow!("Некорректная дата"))?;
    let mut warnings: Vec<String> = Vec::new();
    let (mut incomes, mut passive, mut expenses): (Vec<CfItem>, Vec<CfItem>, Vec<CfItem>) =
        (Vec::new(), Vec::new(), Vec::new());
    let (m_from, m_to) = month_window(today);
    let (m_from_iso, m_to_iso) = (iso(m_from), iso(m_to));
    // регулярным расписаниям и кредитам месяц не указывают — они платят по графику
    let plain = || CfItem {
        src: String::new(),
        name: String::new(),
        schedule: String::new(),
        currency: String::new(),
        native: String::new(),
        monthly_minor: 0,
        monthly: String::new(),
        pays_this_month: true,
        next_payout: None,
        window_from: m_from_iso.clone(),
        window_to: m_to_iso.clone(),
    };

    // 1. активные расписания регулярных операций
    let mut tax_total: i64 = 0;
    let mut tax_items: usize = 0;
    for r in list_rules(conn)? {
        if r.next_due.is_none() {
            continue; // расписание завершено
        }
        let native = monthly_equiv(r.amount_minor, &r.recurrence);
        // если расписание конвертирует сумму — прогнозируем в валюте перевода
        let (conv_minor, conv_cur) = match (&r.to_currency, r.rate_scaled) {
            (Some(tc), Some(rs)) => (
                i64::try_from(div_round_half_even(native as i128 * rs as i128, SCALE as i128)).unwrap_or(native),
                tc.as_str(),
            ),
            _ => (native, r.currency.as_str()),
        };
        let monthly = match to_disp(conn, conv_cur, conv_minor, disp, as_of)? {
            Ok(v) => v,
            Err(w) => {
                warnings.push(format!("{w} на {as_of}: расписание #{} не учтено", r.id));
                continue;
            }
        };
        let name = r
            .category_name
            .clone()
            .unwrap_or_else(|| r.comment.clone().unwrap_or_else(|| "операция".into()));
        // «Налог…», «Налоги» — налоговая категория: её можно исключить из плана,
        // как в отчёте
        if crate::report::is_tax_category(r.category_name.as_deref()) {
            tax_total += monthly;
            tax_items += 1;
            if no_taxes {
                continue;
            }
        }
        let item = CfItem {
            src: "rule".into(),
            name,
            schedule: sched_label(&r.recurrence),
            currency: r.currency.clone(),
            native: format_grouped(native),
            monthly_minor: monthly,
            monthly: format_grouped(monthly),
            ..plain()
        };
        if r.kind == "income" { incomes.push(item) } else { expenses.push(item) }
    }

    // 2. вклады: проценты, накопленные за текущий календарный месяц
    for d in all_deposits(conn)? {
        if d.rate_bp <= 0 {
            continue;
        }
        let (Some(start), Some(end)) = (parse(&d.start_date), parse(&d.end_date)) else { continue };
        if end <= today {
            continue; // вклад уже закрыт
        }
        // первое и последнее «неполные» месяцы считаем по факту: с даты открытия / до даты возврата
        let (w_from, w_to) = (start.max(m_from), end.min(m_to));
        let native = accrued_between(conn, &d, w_from, w_to)?;
        if native <= 0 {
            continue; // в этом месяце вклад ещё (или уже) не работает
        }
        let rows = simulate(conn, &d, as_of)?;
        let pays = rows
            .iter()
            .any(|r| r.interest_minor > 0 && r.date.as_str() >= m_from_iso.as_str() && r.date.as_str() < m_to_iso.as_str());
        let next_payout = rows
            .iter()
            .find(|r| r.interest_minor > 0 && r.date.as_str() >= as_of)
            .map(|r| r.date.clone());
        let monthly = match to_disp(conn, &d.currency, native, disp, as_of)? {
            Ok(v) => v,
            Err(w) => {
                warnings.push(format!("{w} на {as_of}: вклад «{}» не учтён", d.name));
                continue;
            }
        };
        passive.push(CfItem {
            src: "deposit".into(),
            name: d.name.clone(),
            schedule: format!("{}% годовых", rate_pct_label(d.rate_bp)),
            currency: d.currency.clone(),
            native: format_grouped(native),
            monthly_minor: monthly,
            monthly: format_grouped(monthly),
            pays_this_month: pays,
            next_payout,
            window_from: iso(w_from),
            window_to: iso(w_to),
            ..plain()
        });
    }

    // 3. кредиты: текущий обязательный платёж
    let states: HashMap<i64, _> = states_on(conn, as_of)?.into_iter().map(|s| (s.loan_id, s)).collect();
    for loan in all_loans(conn)? {
        let Some(st) = states.get(&loan.id) else { continue };
        if st.closed {
            continue;
        }
        let monthly = match to_disp(conn, &loan.currency, st.monthly_payment_minor, disp, as_of)? {
            Ok(v) => v,
            Err(w) => {
                warnings.push(format!("{w} на {as_of}: кредит «{}» не учтён", loan.name));
                continue;
            }
        };
        expenses.push(CfItem {
            src: "loan".into(),
            name: loan.name.clone(),
            schedule: format!("обязательный платёж • {}% годовых", rate_pct_label(loan.rate_bp)),
            currency: loan.currency.clone(),
            native: st.monthly_payment.clone(),
            monthly_minor: monthly,
            monthly: format_grouped(monthly),
            ..plain()
        });
    }

    let sort = |v: &mut Vec<CfItem>| v.sort_by_key(|i| -i.monthly_minor);
    sort(&mut incomes);
    sort(&mut passive);
    sort(&mut expenses);

    let total = |v: &Vec<CfItem>| v.iter().map(|i| i.monthly_minor as i128).sum::<i128>();
    let (inc, pas, exp) = (total(&incomes), total(&passive), total(&expenses));
    let fmt = |v: i128| format_grouped(i64::try_from(v).unwrap_or(i64::MAX));
    Ok(CashFlow {
        as_of: as_of.to_string(),
        month_from: m_from_iso.clone(),
        month_to: m_to_iso.clone(),
        incomes,
        passive,
        expenses,
        income_total: fmt(inc),
        passive_total: fmt(pas),
        expense_total: fmt(exp),
        net: fmt(inc + pas - exp),
        tax_total_minor: tax_total,
        tax_total: format_grouped(tax_total),
        tax_items,
        no_taxes,
        disp_currency: disp.to_string(),
        warnings,
    })
}

fn with_conn<T>(
    state: &State<'_, AppState>,
    f: impl FnOnce(&Connection) -> Result<T>,
) -> Result<T, String> {
    let g = state.session.lock().unwrap();
    let s: &Session = g.as_ref().ok_or_else(|| "Не выполнен вход".to_string())?;
    f(&s.conn).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn cash_flow(state: State<'_, AppState>, as_of: String, no_taxes: bool, currency: String) -> Result<CashFlow, String> {
    with_conn(&state, |c| build(c, &as_of, no_taxes, &currency))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{add_category, create_rule};
    use crate::db::migrate;
    use crate::deposits::create_deposit;
    use crate::loans::create_loan;

    fn conn() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        migrate(&c).unwrap();
        c
    }

    #[test]
    fn plan_can_be_shown_in_another_currency() {
        let c = conn();
        let sal = add_category(&c, "Зарплата", "income").unwrap();
        create_rule(&c, "2026-01-05", "income", "KZT", 550_000, Some(sal), None, "monthly", None, None, None, None, "2026-03-01").unwrap();
        // 1 USD = 500.00 KZT, 1 RUB = 5.50 KZT
        rates::store(&c, "USD", "2026-03-01", "2026-03-01", 500_000_000, "nbrk", 0).unwrap();
        rates::store(&c, "RUB", "2026-03-01", "2026-03-01", 5_500_000, "nbrk", 0).unwrap();

        let kz = build(&c, "2026-03-01", false, "KZT").unwrap();
        assert_eq!((kz.disp_currency.as_str(), kz.incomes[0].monthly_minor), ("KZT", 550_000));

        // 5 500.00 KZT / 5.50 = 1 000.00 RUB
        let ru = build(&c, "2026-03-01", false, "RUB").unwrap();
        assert_eq!((ru.disp_currency.as_str(), ru.incomes[0].monthly_minor), ("RUB", 100_000));
        assert_eq!(ru.income_total, "1\u{a0}000.00");
        assert_eq!(ru.net, ru.income_total);
        // сама сумма при этом не меняется: родная валюта и пересчёт остаются в строке
        assert_eq!(ru.incomes[0].currency, "KZT");
        // 5 500.00 KZT / 500 = 11.00 USD
        assert_eq!(build(&c, "2026-03-01", false, "USD").unwrap().incomes[0].monthly_minor, 1_100);

        // если курса в валюту отображения нет — строка не исчезает молча
        c.execute("DELETE FROM exchange_rates WHERE currency = 'RUB'", []).unwrap();
        let broken = build(&c, "2026-03-01", false, "RUB").unwrap();
        assert!(broken.incomes.is_empty());
        assert!(broken.warnings.iter().any(|w| w.contains("Нет курса KZT→RUB")), "{:?}", broken.warnings);

        assert!(build(&c, "2026-03-01", false, "GBP").is_err());
    }

    #[test]
    fn tax_rules_can_be_excluded() {
        let c = conn();
        let food = add_category(&c, "Продукты", "expense").unwrap();
        let tax = add_category(&c, "Налоги", "expense").unwrap();
        create_rule(&c, "2026-01-05", "expense", "KZT", 100_000, Some(food), None, "monthly", None, None, None, None, "2026-03-01").unwrap();
        create_rule(&c, "2026-01-15", "expense", "KZT", 40_000, Some(tax), None, "monthly", None, None, None, None, "2026-03-01").unwrap();

        let with = build(&c, "2026-03-01", false, "KZT").unwrap();
        assert_eq!(with.expenses.len(), 2);
        assert_eq!((with.tax_total_minor, with.tax_items), (40_000, 1));
        assert_eq!(with.expense_total, "1\u{a0}400.00");
        assert_eq!(with.net, "-1\u{a0}400.00");

        let without = build(&c, "2026-03-01", true, "KZT").unwrap();
        assert_eq!(without.expenses.len(), 1);
        assert!(!without.expenses.iter().any(|i| i.name == "Налоги"));
        assert_eq!(without.expense_total, "1\u{a0}000.00");
        assert_eq!(without.net, "-1\u{a0}000.00");
        // сумма налогов видна и когда они исключены — сразу понятно, насколько урезался план
        assert_eq!(without.tax_total_minor, 40_000);
        assert!(without.no_taxes);
    }

    #[test]
    fn plan_from_rules_deposits_loans() {
        let c = conn();
        c.execute(
            "INSERT INTO exchange_rates(resolved_for_date, currency, source_date, rate_scaled, quant, source, needs_recheck) VALUES ('2026-03-01','USD','2026-03-01',500000000,1,'nbrk',0)",
            [],
        ).unwrap();
        let food = add_category(&c, "Продукты", "expense").unwrap();
        let sal = add_category(&c, "Зарплата", "income").unwrap();
        // зарплата 400 000 ежемесячно
        create_rule(&c, "2026-01-05", "income", "KZT", 40_000_000, Some(sal), None, "monthly", None, None, None, None, "2026-03-01").unwrap();
        // подписка 100.00 USD еженедельно → 433.33 USD/мес → ×500 = 216 665.00 KZT/мес
        create_rule(&c, "2026-02-03", "expense", "USD", 10_000, Some(food), None, "weekly", None, None, None, None, "2026-03-01").unwrap();
        // вклад 100 000.00 KZT под 12% с ежемесячной капитализацией
        create_deposit(&c, "Вклад", "KZT", 10_000_000, 1200, "2026-01-01", 24, 1, true, false, None, None, "KZ").unwrap();
        // кредит 3 500 000 KZT, 14.5%, 24 мес аннуитет
        create_loan(&c, "Ипотека", "KZT", 350_000_000, 1450, "2026-01-15", 24, "annuity").unwrap();

        let cf = build(&c, "2026-03-01", false, "KZT").unwrap();
        assert_eq!(cf.incomes.len(), 1);
        assert_eq!(cf.incomes[0].monthly_minor, 40_000_000);
        assert_eq!(cf.incomes[0].name, "Зарплата");

        assert_eq!(cf.passive.len(), 1);
        assert_eq!(cf.passive[0].src, "deposit");
        assert!(cf.passive[0].monthly_minor > 95_000 && cf.passive[0].monthly_minor < 130_000,
            "12% на 100 000.00 ≈ 1 000.00–1 300.00/мес: {}", cf.passive[0].monthly_minor);

        assert_eq!(cf.expenses.len(), 2);
        let sub = cf.expenses.iter().find(|e| e.src == "rule").unwrap();
        assert_eq!(sub.monthly_minor, 21_666_500);
        let loan = cf.expenses.iter().find(|e| e.src == "loan").unwrap();
        assert!(loan.monthly_minor > 15_000_000 && loan.monthly_minor < 20_000_000, "аннуитет: {}", loan.monthly_minor);
        assert_eq!(loan.schedule, "обязательный платёж • 14,5% годовых");
        assert_eq!(cf.passive[0].schedule, "12% годовых");
        assert!(cf.warnings.is_empty(), "{:?}", cf.warnings);

        let exp_total = cf.expenses.iter().map(|e| e.monthly_minor as i128).sum::<i128>();
        assert_eq!(cf.expense_total, format_grouped(exp_total as i64));
        let net = cf.incomes[0].monthly_minor as i128 + cf.passive[0].monthly_minor as i128 - exp_total;
        assert_eq!(cf.net, format_grouped(net as i64));
    }

    #[test]
    fn passive_row_is_theoretical_until_the_payout_month() {
        let c = conn();
        // 365 000.00 под 12% с квартальной выплатой: 120.00 в день, первый ряд — 15.04
        create_deposit(&c, "Квартальный", "KZT", 36_500_000, 1200, "2026-01-15", 12, 3, false, false, None, None, "KZ").unwrap();

        let cf = build(&c, "2026-02-10", false, "KZT").unwrap();
        assert_eq!(cf.passive.len(), 1);
        let p = &cf.passive[0];
        assert_eq!(p.monthly_minor, 28 * 12_000, "февраль: 28 × 120.00");
        assert!(!p.pays_this_month, "в феврале выплата не происходит");
        assert_eq!(p.next_payout.as_deref(), Some("2026-04-15"));
        assert_eq!((p.window_from.as_str(), p.window_to.as_str()), ("2026-02-01", "2026-03-01"));

        // в месяц выплаты строка становится реальной; окно — с 1-го числа
        let cf = build(&c, "2026-04-02", false, "KZT").unwrap();
        let p = &cf.passive[0];
        assert!(p.pays_this_month);
        assert_eq!(p.next_payout.as_deref(), Some("2026-04-15"));
        assert_eq!(p.monthly_minor, 30 * 12_000, "апрель: 30 × 120.00");

        // расписания и кредиты/payments флага не касаются
        assert!(cf.incomes.iter().all(|i| i.pays_this_month));
    }

    #[test]
    fn passive_row_window_follows_opening_and_maturity() {
        let c = conn();
        // срок 3 месяца: первый месяц — с 15.01, последний — до 15.04
        create_deposit(&c, "Короткий", "KZT", 36_500_000, 1200, "2026-01-15", 3, 1, false, false, None, None, "KZ").unwrap();

        let p = &build(&c, "2026-01-20", false, "KZT").unwrap().passive[0];
        assert_eq!((p.window_from.as_str(), p.window_to.as_str()), ("2026-01-15", "2026-02-01"));
        assert_eq!(p.monthly_minor, 17 * 12_000);

        let p = &build(&c, "2026-04-02", false, "KZT").unwrap().passive[0];
        assert_eq!((p.window_from.as_str(), p.window_to.as_str()), ("2026-04-01", "2026-04-15"));
        assert_eq!(p.monthly_minor, 14 * 12_000);
        assert!(p.pays_this_month, "последние проценты выплачиваются вместе с возвратом");
    }

    #[test]
    fn finished_rules_skipped() {
        let c = conn();
        let cat = add_category(&c, "Связь", "expense").unwrap();
        // расписание на 1 вхождение: единственная проводка создаётся сразу — план пуст
        create_rule(&c, "2026-01-05", "expense", "KZT", 5_000_00, Some(cat), None, "monthly", Some(1), None, None, None, "2026-03-01").unwrap();
        let cf = build(&c, "2026-03-01", false, "KZT").unwrap();
        assert!(cf.expenses.is_empty());
    }
}

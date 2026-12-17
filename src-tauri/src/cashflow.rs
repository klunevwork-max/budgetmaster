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
use crate::deposits::{all_deposits, simulate};
use crate::loans::{add_months, all_loans, states_on};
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
}

#[derive(Serialize)]
pub struct CashFlow {
    pub as_of: String,
    pub incomes: Vec<CfItem>,
    pub passive: Vec<CfItem>,
    pub expenses: Vec<CfItem>,
    pub income_total: String,
    pub passive_total: String,
    pub expense_total: String,
    pub net: String,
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

/// Перевод минорной суммы в KZT по курсу на дату; None — курса нет.
fn to_kzt(conn: &Connection, cur: &str, minor: i64, as_of: &str) -> Result<Option<i64>> {
    if cur == "KZT" {
        return Ok(Some(minor));
    }
    Ok(match rates::lookup(conn, cur, as_of)? {
        Some(r) => i64::try_from(div_round_half_even(minor as i128 * r.rate_scaled as i128, SCALE as i128)).ok(),
        None => None,
    })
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

pub fn build(conn: &Connection, as_of: &str) -> Result<CashFlow> {
    validate_date(as_of)?;
    let today = parse(as_of).ok_or_else(|| anyhow!("Некорректная дата"))?;
    let mut warnings: Vec<String> = Vec::new();
    let (mut incomes, mut passive, mut expenses): (Vec<CfItem>, Vec<CfItem>, Vec<CfItem>) =
        (Vec::new(), Vec::new(), Vec::new());

    // 1. активные расписания регулярных операций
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
        let Some(monthly) = to_kzt(conn, conv_cur, conv_minor, as_of)? else {
            warnings.push(format!("Нет курса {conv_cur}→KZT на {as_of}: расписание #{} не учтено", r.id));
            continue;
        };
        let name = r
            .category_name
            .clone()
            .unwrap_or_else(|| r.comment.clone().unwrap_or_else(|| "операция".into()));
        let item = CfItem {
            src: "rule".into(),
            name,
            schedule: sched_label(&r.recurrence),
            currency: r.currency.clone(),
            native: format_grouped(native),
            monthly_minor: monthly,
            monthly: format_grouped(monthly),
        };
        if r.kind == "income" { incomes.push(item) } else { expenses.push(item) }
    }

    // 2. вклады: средние начисления на горизонте до 12 месяцев (не дольше срока)
    for d in all_deposits(conn)? {
        if d.rate_bp <= 0 {
            continue;
        }
        let hz = match parse(&d.end_date) {
            Some(end) if end <= today => continue, // вклад уже закрыт
            Some(end) => end.min(add_months(today, 12)),
            None => add_months(today, 12),
        };
        let hz_iso = hz.format("%Y-%m-%d").to_string();
        let rows = simulate(conn, &d, as_of)?;
        let sum: i64 = rows
            .iter()
            .filter(|r| r.date.as_str() > as_of && r.date.as_str() <= hz_iso.as_str())
            .map(|r| r.interest_minor)
            .sum();
        if sum == 0 {
            continue;
        }
        let months = ((hz.year() - today.year()) as i64 * 12 + (hz.month() as i64 - today.month() as i64)).max(1);
        let native = i64::try_from(div_round_half_even(sum as i128, months as i128)).unwrap_or(sum);
        let Some(monthly) = to_kzt(conn, &d.currency, native, as_of)? else {
            warnings.push(format!("Нет курса {}→KZT на {as_of}: вклад «{}» не учтён", d.currency, d.name));
            continue;
        };
        passive.push(CfItem {
            src: "deposit".into(),
            name: d.name.clone(),
            schedule: format!("{}% годовых", crate::deposits::rate_pct_label(d.rate_bp)),
            currency: d.currency.clone(),
            native: format_grouped(native),
            monthly_minor: monthly,
            monthly: format_grouped(monthly),
        });
    }

    // 3. кредиты: текущий обязательный платёж
    let states: HashMap<i64, _> = states_on(conn, as_of)?.into_iter().map(|s| (s.loan_id, s)).collect();
    for loan in all_loans(conn)? {
        let Some(st) = states.get(&loan.id) else { continue };
        if st.closed {
            continue;
        }
        let Some(monthly) = to_kzt(conn, &loan.currency, st.monthly_payment_minor, as_of)? else {
            warnings.push(format!("Нет курса {}→KZT на {as_of}: кредит «{}» не учтён", loan.currency, loan.name));
            continue;
        };
        expenses.push(CfItem {
            src: "loan".into(),
            name: loan.name.clone(),
            schedule: format!("обязательный платёж • {}% годовых", crate::deposits::rate_pct_label(loan.rate_bp)),
            currency: loan.currency.clone(),
            native: st.monthly_payment.clone(),
            monthly_minor: monthly,
            monthly: format_grouped(monthly),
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
        incomes,
        passive,
        expenses,
        income_total: fmt(inc),
        passive_total: fmt(pas),
        expense_total: fmt(exp),
        net: fmt(inc + pas - exp),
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
pub async fn cash_flow(state: State<'_, AppState>, as_of: String) -> Result<CashFlow, String> {
    with_conn(&state, |c| build(c, &as_of))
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
        create_deposit(&c, "Вклад", "KZT", 10_000_000, 1200, "2026-01-01", 24, 1, true, false).unwrap();
        // кредит 3 500 000 KZT, 14.5%, 24 мес аннуитет
        create_loan(&c, "Ипотека", "KZT", 350_000_000, 1450, "2026-01-15", 24, "annuity").unwrap();

        let cf = build(&c, "2026-03-01").unwrap();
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
    fn finished_rules_skipped() {
        let c = conn();
        let cat = add_category(&c, "Связь", "expense").unwrap();
        // расписание на 1 вхождение: единственная проводка создаётся сразу — план пуст
        create_rule(&c, "2026-01-05", "expense", "KZT", 5_000_00, Some(cat), None, "monthly", Some(1), None, None, None, "2026-03-01").unwrap();
        let cf = build(&c, "2026-03-01").unwrap();
        assert!(cf.expenses.is_empty());
    }
}

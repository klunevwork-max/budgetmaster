//! Отчёт о движении баланса за период (начало; конец].
//! Все сводные величины пересчитываются в валюту отчёта (rc); по умолчанию KZT.
//! Курсы — НБРК (кэш в БД + докачка до построения).

use anyhow::{anyhow, bail, Result};
use rusqlite::{params, Connection};
use serde::Serialize;
use std::collections::HashMap;

use crate::data::CURRENCIES;
use crate::dates::validate_date;
use crate::money::{div_round_half_even, format_grouped};
use crate::rates::{self, Rate};

/// «Валютный резерв» — как на экране балансов: USD и EUR вне основных активов.
pub const RESERVES: [&str; 2] = ["USD", "EUR"];

pub struct Period {
    pub start: String,
    pub end: String,
    pub auto: bool,
    pub no_earlier: bool,
}

/// Настройки отчёта: валюта итогов и что исключать.
#[derive(Clone, Debug)]
pub struct ReportOpts {
    pub rc: String,
    pub no_taxes: bool,
    pub no_reserves: bool,
}

impl Default for ReportOpts {
    fn default() -> Self {
        ReportOpts { rc: "KZT".into(), no_taxes: false, no_reserves: false }
    }
}

#[derive(Serialize)]
pub struct ReportCurrency {
    pub currency: String,
    pub start: String,
    pub end: String,
    pub delta: String,
}

#[derive(Serialize)]
pub struct ReportRate {
    pub kind: String,
    pub currency: String,
    pub rate: String,
    pub source_date: String,
    pub source: String,
    pub gap_days: i64,
}

/// Строка таблицы переоценки: остаток на начало, курсы НБРК в тенге на границы периода
/// (в том виде, в каком заданы; для строк KZT — курс валюты отчёта к тенге), дельта этих
/// курсов и эффект пересчёта в валюте отчёта.
#[derive(Serialize)]
pub struct RevalRow {
    pub currency: String,
    /// пара отображаемого курса, напр. "USD/KZT" или "RUB/KZT" для строки тенге
    pub rate_pair: String,
    pub bal_start: String,
    pub rate_start: Option<String>,
    pub rate_end: Option<String>,
    pub rate_delta: Option<String>,
    pub effect: Option<String>,
}

/// Движение за период: проводка операции, начисление по вкладу или платёж по кредиту
/// (для всплывающего списка).
#[derive(Serialize)]
pub struct Movement {
    pub date: String,
    /// "income" | "expense" | "deposit" | "loan"
    pub kind: String,
    pub currency: String,
    pub amount: String,
    #[serde(skip)]
    pub amount_minor: i64,
    /// категория операции или название вклада/кредита
    pub label: Option<String>,
    pub comment: Option<String>,
}

/// Итоги движений по одной валюте: суммы в родной валюте и пересчёт в валюту отчёта
/// (None — не хватило курса на какую-то дату).
#[derive(Serialize)]
pub struct FlowRow {
    pub currency: String,
    pub income: String,
    pub expense: String,
    pub deposit: String,
    pub loan: String,
    pub income_rc: Option<String>,
    pub expense_rc: Option<String>,
    pub deposit_rc: Option<String>,
    pub loan_rc: Option<String>,
    pub net_rc: Option<String>,
}

#[derive(Serialize)]
pub struct Report {
    pub start_date: String,
    pub end_date: String,
    pub auto_start: bool,
    pub report_currency: String,
    pub currencies: Vec<ReportCurrency>,
    pub delta_with_reval: Option<String>,
    pub delta_no_reval: Option<String>,
    pub reval_effect: Option<String>,
    pub reval_rows: Vec<RevalRow>,
    pub flows: Vec<FlowRow>,
    pub income_total: Option<String>,
    pub expense_total: Option<String>,
    pub deposit_total: Option<String>,
    pub loan_total: Option<String>,
    pub net_total: Option<String>,
    pub movements: Vec<Movement>,
    pub ops_count: usize,
    pub ops_excluded: usize,
    pub unmarked_with_reval: Option<String>,
    pub unmarked_no_reval: Option<String>,
    pub rates: Vec<ReportRate>,
    pub warnings: Vec<String>,
}

fn cur_pos(c: &str) -> usize {
    CURRENCIES.iter().position(|x| *x == c).unwrap_or(usize::MAX)
}

fn fmt_rate(rs: i64) -> String {
    let cents = i64::try_from(div_round_half_even(rs as i128, 10_000)).unwrap_or(0);
    format!("{}.{:02}", cents / 100, (cents % 100).abs())
}

fn fmt_signed(rs: i64) -> String {
    if rs >= 0 { format!("+{}", fmt_rate(rs)) } else { format!("−{}", fmt_rate(-rs)) }
}

fn fmt_minor(v: i128) -> Result<String> {
    Ok(format_grouped(i64::try_from(v).map_err(|_| anyhow!("Переполнение суммы"))?))
}

/// Курс для показа — биржевой, в тенге за 1 единицу; для тенге-строки — курс валюты отчёта.
fn shown_cur<'c>(cur: &'c str, rc: &'c str) -> &'c str {
    if cur == "KZT" { rc } else { cur }
}

/// Налоговая категория определяется по имени: «Налог», «Налоги», «Налоговый…».
/// Служебных признаков у категорий больше нет, так что это единое правило для
/// отчёта и денежного потока.
pub fn is_tax_category(name: Option<&str>) -> bool {
    name.map_or(false, |n| n.trim().to_lowercase().starts_with("налог"))
}

fn report_rate(kind: &str, cur: &str, r: &Rate, as_of: &str) -> ReportRate {
    ReportRate {
        kind: kind.to_string(),
        currency: cur.to_string(),
        rate: fmt_rate(r.rate_scaled),
        source_date: r.source_date.clone(),
        source: r.source.clone(),
        gap_days: rates::gap_days(as_of, &r.source_date),
    }
}

pub fn resolve_period(conn: &Connection, end: &str, start: Option<&str>) -> Result<Period> {
    validate_date(end)?;
    match start {
        Some(s) => {
            validate_date(s)?;
            if s >= end {
                bail!("Дата начала должна быть раньше даты отчёта");
            }
            Ok(Period { start: s.to_string(), end: end.to_string(), auto: false, no_earlier: false })
        }
        None => {
            let prev: Option<String> = conn.query_row(
                "SELECT max(date) FROM balance_snapshots WHERE date < ?1 AND is_draft = 0",
                params![end],
                |r| r.get(0),
            )?;
            Ok(match prev {
                Some(d) => Period { start: d, end: end.to_string(), auto: true, no_earlier: false },
                None => Period { start: end.to_string(), end: end.to_string(), auto: true, no_earlier: true },
            })
        }
    }
}

/// Последняя дата, по которой хоть что-то заведено (не черновики): фиксации
/// балансов, операции, платежи по кредитам, пополнения вкладов. Дата отчёта по умолчанию.
pub fn latest_activity(conn: &Connection) -> Result<Option<String>> {
    let d: Option<String> = conn.query_row(
        "SELECT max(date) FROM (
            SELECT date FROM balance_snapshots WHERE is_draft = 0
            UNION ALL SELECT date FROM operations
            UNION ALL SELECT date FROM loan_payments
            UNION ALL SELECT date FROM deposit_topups
         )",
        [],
        |r| r.get(0),
    )?;
    Ok(d)
}

/// Даты, на которые понадобятся курсы НБРК: границы периода и все даты движений
/// в валюте, отличной от валюты отчёта.
pub fn needed_dates(conn: &Connection, p: &Period, opts: &ReportOpts) -> Result<Vec<String>> {
    let mut v = vec![p.start.clone(), p.end.clone()];
    let mut st = conn.prepare(
        "SELECT DISTINCT date FROM operations WHERE date > ?1 AND date <= ?2 AND currency <> 'KZT'",
    )?;
    let rows = st.query_map(params![p.start, p.end], |r| r.get::<_, String>(0))?;
    for d in rows {
        v.push(d?);
    }
    let (deps, _) = deposit_interest_in_period(conn, &p.start, &p.end, &opts.rc)?;
    for d in deps {
        v.push(d.date);
    }
    let (loan_dates, _) = loan_dates_in_period(conn, &p.start, &p.end, &opts.rc)?;
    for d in loan_dates {
        v.push(d);
    }
    v.sort();
    v.dedup();
    Ok(v)
}

fn line_where(opts: &ReportOpts) -> String {
    let mut w = String::from(" WHERE 1=1");
    if opts.no_taxes {
        w.push_str(" AND l.is_tax = 0");
    }
    if opts.no_reserves {
        w.push_str(" AND l.currency NOT IN ('USD','EUR')");
    }
    w
}

fn line_currencies(conn: &Connection, opts: &ReportOpts) -> Result<Vec<String>> {
    let sql = format!("SELECT DISTINCT currency FROM balance_lines l{}", line_where(opts));
    let mut st = conn.prepare(&sql)?;
    let mut v = st
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<std::result::Result<Vec<String>, _>>()?;
    v.sort_by_key(|c| cur_pos(c));
    Ok(v)
}

fn balances_on(conn: &Connection, date: &str, opts: &ReportOpts) -> Result<HashMap<String, i64>> {
    let sql = format!(
        "SELECT l.currency,
                sum((SELECT s.amount_minor FROM balance_snapshots s
                      WHERE s.line_id = l.id AND s.date <= ?1 AND s.is_draft = 0 ORDER BY s.date DESC LIMIT 1))
         FROM balance_lines l{} GROUP BY l.currency",
        line_where(opts)
    );
    let mut st = conn.prepare(&sql)?;
    let rows = st.query_map(params![date], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?.unwrap_or(0)))
    })?;
    Ok(rows.collect::<std::result::Result<HashMap<_, _>, _>>()?)
}

fn snapshot_warning(conn: &Connection, label: &str, date: &str, warnings: &mut Vec<String>) -> Result<()> {
    let last: Option<String> = conn.query_row(
        "SELECT max(date) FROM balance_snapshots WHERE date <= ?1 AND is_draft = 0",
        params![date],
        |r| r.get(0),
    )?;
    match last {
        Some(d) if d == date => {}
        Some(d) => warnings.push(format!(
            "На {label} ({date}) нет позиций: использованы последние известные (от {d})"
        )),
        None => warnings.push(format!(
            "На {label} ({date}) нет ни одной позиции: остатки считаются нулевыми"
        )),
    }
    Ok(())
}

/// Движения по кредитам за период (start; end]: платежи по графику, у которых дата
/// прошла (факт оплаты не ведётся — считаем исполненным), и частичные погашения
/// из loan_payments. Возвращает строки движений и даты, для которых нужен курс.
pub fn loan_movements_in_period(
    conn: &Connection,
    start: &str,
    end: &str,
    rc: &str,
) -> Result<(Vec<Movement>, Vec<String>)> {
    use crate::loans::{all_loans, repayments_for, simulate};
    let mut out: Vec<Movement> = Vec::new();
    let mut dates: Vec<String> = Vec::new();
    for loan in all_loans(conn)? {
        for row in simulate(conn, &loan, end)? {
            if row.status != "paid" || row.date.as_str() <= start || row.date.as_str() > end {
                continue;
            }
            if row.payment_minor == 0 {
                continue;
            }
            if loan.currency != rc {
                dates.push(row.date.clone());
            }
            out.push(Movement {
                date: row.date,
                kind: "loan".to_string(),
                currency: loan.currency.clone(),
                amount: format_grouped(row.payment_minor),
                amount_minor: row.payment_minor,
                label: Some(loan.name.clone()),
                comment: Some("платёж по графику".to_string()),
            });
        }
        for rep in repayments_for(conn, loan.id)? {
            if rep.date.as_str() <= start || rep.date.as_str() > end {
                continue;
            }
            if loan.currency != rc {
                dates.push(rep.date.clone());
            }
            out.push(Movement {
                date: rep.date,
                kind: "loan".to_string(),
                currency: loan.currency.clone(),
                amount: rep.amount,
                amount_minor: rep.amount_minor,
                label: Some(loan.name.clone()),
                comment: Some(if rep.mode == "term" { "частичное погашение (срок)".to_string() } else { "частичное погашение (платёж)".to_string() }),
            });
        }
    }
    out.sort_by(|a, b| a.date.cmp(&b.date).then_with(|| a.label.cmp(&b.label)));
    dates.sort();
    dates.dedup();
    Ok((out, dates))
}

/// Только даты платежей по кредитам — для needed_dates.
pub fn loan_dates_in_period(
    conn: &Connection,
    start: &str,
    end: &str,
    rc: &str,
) -> Result<(Vec<String>, usize)> {
    let (rows, dates) = loan_movements_in_period(conn, start, end, rc)?;
    Ok((dates, rows.len()))
}

struct RateBook<'a> {
    conn: &'a Connection,
    cache: HashMap<(String, String), Option<Rate>>,
}

impl<'a> RateBook<'a> {
    fn new(conn: &'a Connection) -> Self {
        RateBook { conn, cache: HashMap::new() }
    }

    fn get(&mut self, cur: &str, date: &str) -> Result<Option<Rate>> {
        let key = (cur.to_string(), date.to_string());
        if let Some(v) = self.cache.get(&key) {
            return Ok(v.clone());
        }
        let v = rates::lookup(self.conn, cur, date)?;
        self.cache.insert(key, v.clone());
        Ok(v)
    }

    /// Сумма `minor` в валюте `cur` на дату `date`, пересчитанная в валюту `rc` (минорные единицы rc).
    fn value_in(&mut self, minor: i64, cur: &str, rc: &str, date: &str) -> Result<Option<i64>> {
        if cur == rc {
            return Ok(Some(minor));
        }
        let a = self.get(cur, date)?;
        let b = self.get(rc, date)?;
        Ok(match (a, b) {
            (Some(a), Some(b)) => i64::try_from(
                div_round_half_even(minor as i128 * a.rate_scaled as i128, b.rate_scaled as i128),
            ).ok(),
            _ => None,
        })
    }
}

/// Начисления по вкладам (таблица deposits), попавшие в период (start; end].
/// Возвращает строки движений и даты, для которых нужен курс (отличная от rc валюта вклада).
pub fn deposit_interest_in_period(
    conn: &Connection,
    start: &str,
    end: &str,
    rc: &str,
) -> Result<(Vec<Movement>, Vec<String>)> {
    use crate::deposits::{all_deposits, simulate};
    let mut out: Vec<Movement> = Vec::new();
    let mut dates: Vec<String> = Vec::new();
    for dep in all_deposits(conn)? {
        if dep.rate_bp <= 0 { continue }
        for row in simulate(conn, &dep, end)? {
            if row.status != "paid" || row.date.as_str() <= start || row.date.as_str() > end { continue }
            if row.interest_minor == 0 { continue }
            if dep.currency != rc { dates.push(row.date.clone()) }
            out.push(Movement {
                date: row.date,
                kind: "deposit".to_string(),
                currency: dep.currency.clone(),
                amount: format_grouped(row.interest_minor),
                amount_minor: row.interest_minor,
                label: Some(dep.name.clone()),
                comment: None,
            });
        }
    }
    out.sort_by(|a, b| a.date.cmp(&b.date).then_with(|| a.label.cmp(&b.label)));
    dates.sort();
    dates.dedup();
    Ok((out, dates))
}

struct FlowAcc {
    income: i64,
    expense: i64,
    deposit: i64,
    loan: i64,
    income_rc: i128,
    expense_rc: i128,
    deposit_rc: i128,
    loan_rc: i128,
    rc_ok: bool,
}

impl Default for FlowAcc {
    fn default() -> Self {
        FlowAcc { income: 0, expense: 0, deposit: 0, loan: 0, income_rc: 0, expense_rc: 0, deposit_rc: 0, loan_rc: 0, rc_ok: true }
    }
}

pub fn build(conn: &Connection, p: &Period, opts: &ReportOpts) -> Result<Report> {
    if !CURRENCIES.contains(&opts.rc.as_str()) {
        bail!("Недопустимая валюта отчёта");
    }
    let rc = opts.rc.as_str();
    let mut warnings: Vec<String> = Vec::new();
    if p.no_earlier {
        warnings.push(
            "Нет позиций раньше даты отчёта: период пустой, изменения нулевые. Добавьте более ранние позиции или выберите дату начала вручную."
                .to_string(),
        );
    } else {
        snapshot_warning(conn, "начало периода", &p.start, &mut warnings)?;
    }
    snapshot_warning(conn, "конец периода", &p.end, &mut warnings)?;

    let currencies = line_currencies(conn, opts)?;
    let bal_start = balances_on(conn, &p.start, opts)?;
    let bal_end = balances_on(conn, &p.end, opts)?;
    let mut book = RateBook::new(conn);

    let (mut with_end, mut with_start, mut no_reval) = (0i128, 0i128, 0i128);
    let (mut ok_with, mut ok_no) = (true, true);
    let mut used: Vec<ReportRate> = Vec::new();
    let mut rows: Vec<ReportCurrency> = Vec::new();
    // для таблицы переоценки: остаток на начало и отображаемые курсы НБРК на границы периода
    let mut reval: HashMap<String, (i64, Option<i64>, Option<i64>)> = HashMap::new();
    let pair_of = |cur: &str| format!("{}/KZT", shown_cur(cur, rc));

    for cur in &currencies {
        let bs = bal_start.get(cur).copied().unwrap_or(0);
        let be = bal_end.get(cur).copied().unwrap_or(0);
        let delta = be.checked_sub(bs).ok_or_else(|| anyhow!("Переполнение суммы"))?;
        rows.push(ReportCurrency {
            currency: cur.clone(),
            start: format_grouped(bs),
            end: format_grouped(be),
            delta: format_grouped(delta),
        });
        let cx = reval.entry(cur.clone()).or_insert((bs, None, None));

        if be != 0 || delta != 0 {
            match book.value_in(be, cur, rc, &p.end)? {
                Some(v) => {
                    with_end += v as i128;
                    no_reval += book.value_in(delta, cur, rc, &p.end)?.unwrap_or(0) as i128;
                    cx.2 = book.get(shown_cur(cur, rc), &p.end)?.map(|r| r.rate_scaled);
                }
                None => {
                    ok_with = false;
                    ok_no = false;
                    warnings.push(format!("Нет курса для пересчёта {cur} в {rc} на {}", p.end));
                }
            }
            if cur.as_str() != "KZT" {
                if let Some(r) = book.get(cur, &p.end)? {
                    used.push(report_rate("конец", cur, &r, &p.end));
                }
            }
        }
        if bs != 0 {
            match book.value_in(bs, cur, rc, &p.start)? {
                Some(v) => {
                    with_start += v as i128;
                    cx.1 = book.get(shown_cur(cur, rc), &p.start)?.map(|r| r.rate_scaled);
                }
                None => {
                    ok_with = false;
                    warnings.push(format!("Нет курса для пересчёта {cur} в {rc} на {}", p.start));
                }
            }
            if cur.as_str() != "KZT" {
                if let Some(r) = book.get(cur, &p.start)? {
                    used.push(report_rate("начало", cur, &r, &p.start));
                }
            }
        }
    }

    let delta_with = with_end - with_start;

    // Таблица переоценки: эффект = остаток на начало, пересчитанный по курсам конца и начала.
    // Валюта самого отчёта не переоценивается; KZT попадает в таблицу, если отчёт не в тенге.
    let mut reval_rows: Vec<RevalRow> = Vec::new();
    for cur in &currencies {
        if cur.as_str() == rc {
            continue;
        }
        let Some((bs, rs, re)) = reval.get(cur) else { continue };
        if *bs == 0 {
            continue; // нет остатка на начало — переоценка нулевая
        }
        let pair = match (rs, re) {
            (Some(a), Some(b)) => (*a, *b),
            _ => {
                reval_rows.push(RevalRow {
                    currency: cur.clone(),
                    rate_pair: pair_of(cur),
                    bal_start: format_grouped(*bs),
                    rate_start: None,
                    rate_end: None,
                    rate_delta: None,
                    effect: None,
                });
                continue;
            }
        };
        let (rs, re) = pair;
        let e_start = book.value_in(*bs, cur, rc, &p.start)?;
        let e_end = book.value_in(*bs, cur, rc, &p.end)?;
        let effect = match (e_start, e_end) {
            (Some(a), Some(b)) => Some(fmt_minor(b as i128 - a as i128)?),
            _ => None,
        };
        reval_rows.push(RevalRow {
            currency: cur.clone(),
            rate_pair: pair_of(cur),
            bal_start: format_grouped(*bs),
            rate_start: Some(fmt_rate(rs)),
            rate_end: Some(fmt_rate(re)),
            rate_delta: Some(fmt_signed(re - rs)),
            effect,
        });
    }

    // Движения: проводки операций + начисления вкладов (одним списком для всплывающего детализатора).
    let mut flows: HashMap<String, FlowAcc> = HashMap::new();
    let mut movements: Vec<Movement> = Vec::new();
    let (mut ops_count, mut excluded) = (0usize, 0usize);

    {
        let mut st = conn.prepare(
            "SELECT o.date, o.currency, o.type, o.amount_minor, c.name, o.comment
             FROM operations o LEFT JOIN categories c ON c.id = o.category_id
             WHERE o.date > ?1 AND o.date <= ?2 ORDER BY o.date, o.id",
        )?;
        let ops = st
            .query_map(params![p.start, p.end], |r| {
                Ok((
                    r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?, r.get::<_, Option<String>>(4)?, r.get::<_, Option<String>>(5)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        for (date, cur, kind, minor, cat, comment) in ops {
            if opts.no_taxes && is_tax_category(cat.as_deref()) {
                continue;
            }
            if opts.no_reserves && RESERVES.contains(&cur.as_str()) {
                continue;
            }
            ops_count += 1;
            let e = flows.entry(cur.clone()).or_default();
            match book.value_in(minor, &cur, rc, &date)? {
                Some(v) => {
                    if kind == "income" {
                        e.income = e.income.checked_add(minor).ok_or_else(|| anyhow!("Переполнение суммы"))?;
                        e.income_rc += v as i128;
                    } else {
                        e.expense = e.expense.checked_add(minor).ok_or_else(|| anyhow!("Переполнение суммы"))?;
                        e.expense_rc += v as i128;
                    }
                }
                None => {
                    e.rc_ok = false;
                    excluded += 1;
                    // родную сумму всё равно показываем
                    if kind == "income" {
                        e.income = e.income.checked_add(minor).ok_or_else(|| anyhow!("Переполнение суммы"))?;
                    } else {
                        e.expense = e.expense.checked_add(minor).ok_or_else(|| anyhow!("Переполнение суммы"))?;
                    }
                }
            }
            movements.push(Movement {
                date, kind, amount: format_grouped(minor), amount_minor: minor, label: cat, comment, currency: cur,
            });
        }
    }

    // начисления по вкладам — тот же блок движений, отдельной категорией «депозит»
    let (dep_rows, _) = deposit_interest_in_period(conn, &p.start, &p.end, rc)?;
    let mut dep_rc_ok = true;
    for m in dep_rows {
        if opts.no_reserves && RESERVES.contains(&m.currency.as_str()) {
            continue;
        }
        let minor = m.amount_minor;
        let e = flows.entry(m.currency.clone()).or_default();
        e.deposit = e.deposit.checked_add(minor).ok_or_else(|| anyhow!("Переполнение суммы"))?;
        match book.value_in(minor, &m.currency, rc, &m.date)? {
            Some(v) => {
                e.deposit_rc += v as i128;
            }
            None => {
                e.rc_ok = false;
                dep_rc_ok = false;
                let name = m.label.clone().unwrap_or_default();
                warnings.push(format!(
                    "Нет курса для пересчёта {} в {rc} на {} — начисление «{name}» показано только в родной валюте",
                    m.currency, m.date
                ));
            }
        }
        movements.push(m);
    }

    // платежи по кредитам — денежный отток: платежи по графику (дата прошла — считаем
    // исполненными) и частичные погашения
    let (loan_rows, _) = loan_movements_in_period(conn, &p.start, &p.end, rc)?;
    let mut loan_rc_ok = true;
    for m in loan_rows {
        if opts.no_reserves && RESERVES.contains(&m.currency.as_str()) {
            continue;
        }
        let minor = m.amount_minor;
        let e = flows.entry(m.currency.clone()).or_default();
        e.loan = e.loan.checked_add(minor).ok_or_else(|| anyhow!("Переполнение суммы"))?;
        match book.value_in(minor, &m.currency, rc, &m.date)? {
            Some(v) => {
                e.loan_rc += v as i128;
            }
            None => {
                e.rc_ok = false;
                loan_rc_ok = false;
                let name = m.label.clone().unwrap_or_default();
                warnings.push(format!(
                    "Нет курса для пересчёта {} в {rc} на {} — платёж по «{name}» учтён только в родной валюте",
                    m.currency, m.date
                ));
            }
        }
        movements.push(m);
    }
    movements.sort_by(|a, b| a.date.cmp(&b.date));

    let mut inc_total = 0i128;
    let mut exp_total = 0i128;
    let mut dep_total = 0i128;
    let mut loan_total = 0i128;
    let mut all_inc = true;
    let mut all_exp = true;
    let mut all_dep = true;
    let mut all_loan = true;
    let mut flow_rows: Vec<FlowRow> = Vec::new();
    let mut keys: Vec<&String> = flows.keys().collect();
    keys.sort_by_key(|c| cur_pos(c));
    for cur in keys {
        let e = &flows[cur];
        inc_total += e.income_rc;
        exp_total += e.expense_rc;
        dep_total += e.deposit_rc;
        loan_total += e.loan_rc;
        if e.income != 0 && !e.rc_ok { all_inc = false }
        if e.expense != 0 && !e.rc_ok { all_exp = false }
        if e.deposit != 0 && !e.rc_ok { all_dep = false }
        if e.loan != 0 && !e.rc_ok { all_loan = false }
        let net = if e.rc_ok { Some(fmt_minor(e.income_rc + e.deposit_rc - e.expense_rc - e.loan_rc)?) } else { None };
        flow_rows.push(FlowRow {
            currency: cur.clone(),
            income: format_grouped(e.income),
            expense: format_grouped(e.expense),
            deposit: format_grouped(e.deposit),
            loan: format_grouped(e.loan),
            income_rc: e.rc_ok.then(|| fmt_minor(e.income_rc).ok()).flatten(),
            expense_rc: e.rc_ok.then(|| fmt_minor(e.expense_rc).ok()).flatten(),
            deposit_rc: e.rc_ok.then(|| fmt_minor(e.deposit_rc).ok()).flatten(),
            loan_rc: e.rc_ok.then(|| fmt_minor(e.loan_rc).ok()).flatten(),
            net_rc: net,
        });
    }

    // Баланс объясняется операциями, депозитными начислениями и кредитами: у вкладов
    // дата начисления прошла (выплата или капитализация), у кредитов платёж ушёл деньгами.
    // Не хватило курса для какой-то позиции — сверка неопределима.
    let ops_net_rc = inc_total - exp_total;
    let explained = ops_net_rc + dep_total - loan_total;
    let explained_ok = all_dep && dep_rc_ok && all_loan && loan_rc_ok;
    let unmarked_with = if ok_with && explained_ok { Some(fmt_minor(delta_with - explained)?) } else { None };
    let unmarked_no = if ok_no && explained_ok { Some(fmt_minor(no_reval - explained)?) } else { None };

    Ok(Report {
        start_date: p.start.clone(),
        end_date: p.end.clone(),
        auto_start: p.auto,
        report_currency: rc.to_string(),
        currencies: rows,
        delta_with_reval: if ok_with { Some(fmt_minor(delta_with)?) } else { None },
        delta_no_reval: if ok_no { Some(fmt_minor(no_reval)?) } else { None },
        reval_effect: if ok_with && ok_no { Some(fmt_minor(delta_with - no_reval)?) } else { None },
        reval_rows,
        flows: flow_rows,
        income_total: if all_inc { Some(fmt_minor(inc_total)?) } else { None },
        expense_total: if all_exp { Some(fmt_minor(exp_total)?) } else { None },
        deposit_total: if all_dep && dep_rc_ok { Some(fmt_minor(dep_total)?) } else { None },
        loan_total: if all_loan && loan_rc_ok { Some(fmt_minor(loan_total)?) } else { None },
        net_total: if explained_ok && all_inc && all_exp { Some(fmt_minor(explained)?) } else { None },
        movements,
        ops_count,
        ops_excluded: excluded,
        unmarked_with_reval: unmarked_with,
        unmarked_no_reval: unmarked_no,
        rates: used,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::migrate;
    use crate::deposits::create_deposit;
    use crate::loans::{create_loan, record_repayment};
    use rusqlite::Connection;

    fn conn() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        migrate(&c).unwrap();
        c
    }

    fn opts(rc: &str, taxes: bool, reserves: bool) -> ReportOpts {
        ReportOpts { rc: rc.into(), no_taxes: taxes, no_reserves: reserves }
    }

    #[test]
    fn latest_activity_ignores_drafts() {
        let c = conn();
        assert_eq!(latest_activity(&c).unwrap(), None);
        c.execute("INSERT INTO balance_lines(kind, name, currency) VALUES ('cash','A','KZT')", []).unwrap();
        c.execute(
            "INSERT INTO balance_snapshots(line_id, date, amount_minor, is_draft) VALUES
             (1, '2026-02-01', 100, 0), (1, '2026-03-05', 100, 1)",
            [],
        ).unwrap();
        assert_eq!(latest_activity(&c).unwrap().as_deref(), Some("2026-02-01")); // черновик не считается
        let dep = create_deposit(&c, "Вклад", "KZT", 10_000_00, 1000, "2026-01-01", 12, 3, true, false, None, None, "KZ").unwrap();
        c.execute("INSERT INTO deposit_topups(deposit_id, date, amount_minor) VALUES (?1, '2026-05-10', 5000)", params![dep]).unwrap();
        assert_eq!(latest_activity(&c).unwrap().as_deref(), Some("2026-05-10"));
    }

    #[test]
    fn report_reval_flows_and_filters() {
        let c = conn();
        c.execute("INSERT INTO balance_lines(kind, name, currency) VALUES ('cash','Наличные','USD')", []).unwrap();
        c.execute("INSERT INTO balance_lines(kind, name, currency) VALUES ('cash','Тенге','KZT')", []).unwrap();
        c.execute("INSERT INTO balance_lines(kind, name, currency) VALUES ('cash','Налоговый','KZT')", []).unwrap();
        c.execute("UPDATE balance_lines SET is_tax = 1 WHERE id = 3", []).unwrap();
        c.execute("INSERT INTO balance_snapshots(line_id, date, amount_minor, is_draft) VALUES (1, '2026-01-10', 1000000, 0)", []).unwrap();
        c.execute("INSERT INTO balance_snapshots(line_id, date, amount_minor, is_draft) VALUES (2, '2026-01-10', 500000, 0)", []).unwrap();
        c.execute("INSERT INTO balance_snapshots(line_id, date, amount_minor, is_draft) VALUES (3, '2026-01-10', 400000, 0)", []).unwrap();
        c.execute(
            "INSERT INTO exchange_rates(resolved_for_date, currency, source_date, rate_scaled, quant, source, needs_recheck) VALUES
             ('2026-01-10','USD','2026-01-10',480000000,1,'nbrk',0),
             ('2026-02-10','USD','2026-02-10',480000000,1,'nbrk',0),
             ('2026-02-15','USD','2026-02-15',490000000,1,'nbrk',0),
             ('2026-03-01','USD','2026-03-01',500000000,1,'nbrk',0),
             ('2026-01-10','RUB','2026-01-10',4800000,1,'nbrk',0),
             ('2026-03-01','RUB','2026-03-01',5400000,1,'nbrk',0)",
            [],
        ).unwrap();
        // вклад 365 000 KZT, 12% годовых, капитализация ежемесячно: 15.02 начислено ровно 3 720.00
        create_deposit(&c, "Вклад", "KZT", 36_500_000, 1200, "2026-01-15", 3, 1, true, false, None, None, "KZ").unwrap();
        // кредит 12 000.00 KZT под 0%: платёж 1 000.00 выходит 15.02, плюс гашение 3 000.00 20.02
        let loan_id = create_loan(&c, "Кредит", "KZT", 1_200_000, 0, "2026-01-15", 12, "annuity").unwrap();
        record_repayment(&c, loan_id, "2026-02-20", 300_000, "payment").unwrap();
        // операции: доход 100 USD (10.02), расход 500 KZT «Продукты», расход 1000 KZT «Налоги» (tax)
        c.execute("INSERT INTO categories(name, type) VALUES ('Продукты','expense'), ('Налоги','expense')", []).unwrap();
        c.execute("INSERT INTO operations(date, type, currency, amount_minor, category_id, comment) VALUES ('2026-02-10','income','USD',10000,NULL,'')", []).unwrap();
        c.execute("INSERT INTO operations(date, type, currency, amount_minor, category_id, comment) VALUES ('2026-02-20','expense','KZT',50000,1,'')", []).unwrap();
        c.execute("INSERT INTO operations(date, type, currency, amount_minor, category_id, comment) VALUES ('2026-02-21','expense','KZT',100000,2,'')", []).unwrap();

        let p = Period { start: "2026-01-10".into(), end: "2026-03-01".into(), auto: false, no_earlier: false };
        let rep = build(&c, &p, &opts("KZT", false, false)).unwrap();
        assert_eq!(rep.report_currency, "KZT");

        // переоценка: остаток 10 000 USD, курс 480 → 500, эффект +200 000.00
        assert_eq!(rep.reval_rows.len(), 1);
        let r = &rep.reval_rows[0];
        assert_eq!((r.currency.as_str(), r.rate_pair.as_str(), r.rate_start.as_deref(), r.rate_end.as_deref(), r.rate_delta.as_deref()),
            ("USD", "USD/KZT", Some("480.00"), Some("500.00"), Some("+20.00")));
        assert_eq!(r.effect.as_deref(), Some(format_grouped(20_000_000).as_str()));
        assert_eq!(rep.reval_effect, r.effect);
        // движение без пересчёта = расходы и доходы по курсу конца периода:
        // доход 100 USD по курсу дня 480 = 48 000.00; расходы 500 + 1000 = 1500.00; нетто 46 500.00
        assert_eq!(rep.income_total.as_deref(), Some(format_grouped(4_800_000).as_str()));
        assert_eq!(rep.expense_total.as_deref(), Some(format_grouped(150_000).as_str()));
        // нетто = доход − расход + депозит − кредиты = 48 000 − 1 500 + 3 720 − 4 000 = 46 220.00
        assert_eq!(rep.net_total.as_deref(), Some(format_grouped(4_622_000).as_str()));
        // депозит: 3 720.00 KZT; кредиты: 4 000.00 KZT (платёж 1 000 + гашение 3 000)
        assert_eq!(rep.deposit_total.as_deref(), Some(format_grouped(372_000).as_str()));
        assert_eq!(rep.loan_total.as_deref(), Some(format_grouped(400_000).as_str()));
        // сверка: дельта с переоценкой = переоценка USD-остатка (480→500 на 10 000.00) = +200 000.00;
        // объясняющие = операции (48 000 − 1 500) + депозит 3 720 − кредиты 4 000 = 46 220.00
        assert_eq!(rep.unmarked_with_reval.as_deref(), Some(format_grouped(15_378_000).as_str()));
        // без переоценки дельта нулевая (сдвигов остатков нет) → минус объясняющие
        assert_eq!(rep.unmarked_no_reval.as_deref(), Some(format_grouped(-4_622_000).as_str()));
        // движения: 3 операции + начисление + 2 кредитных, по датам
        assert_eq!(rep.movements.len(), 6);
        assert_eq!(rep.movements.iter().map(|m| m.kind.as_str()).collect::<Vec<_>>(),
            vec!["income", "deposit", "loan", "expense", "loan", "expense"]); // 10.02, 15.02, 15.02, 20.02, 20.02, 21.02
        assert_eq!(rep.movements[1].label.as_deref(), Some("Вклад"));
        assert_eq!(rep.movements[2].comment.as_deref(), Some("платёж по графику"));
        assert_eq!(rep.movements[4].comment.as_deref(), Some("частичное погашение (платёж)"));

        // налоги исключены: остался один расход 500.00; движений −1
        let rep2 = build(&c, &p, &opts("KZT", true, false)).unwrap();
        assert_eq!(rep2.expense_total.as_deref(), Some(format_grouped(50_000).as_str()));
        assert_eq!(rep2.movements.len(), 5);
        assert_eq!(rep2.ops_count, 2);

        // резервы исключены: пропали USD-остаток, USD-доход; переоценки нет
        let rep3 = build(&c, &p, &opts("KZT", false, true)).unwrap();
        assert!(rep3.reval_rows.is_empty());
        assert_eq!(rep3.income_total.as_deref(), Some(format_grouped(0).as_str()));
        assert_eq!(rep3.ops_count, 2);
        assert!(!rep3.currencies.iter().any(|x| x.currency == "USD"));

        // отчёт в USD: KZT переоценивается (курс тенге к доллару упал → эффект отрицательный);
        // курс показываем биржевой USD/KZT, как задан в НБРК, а не перевёрнутый 1/480
        let rep4 = build(&c, &p, &opts("USD", false, false)).unwrap();
        let kzt = rep4.reval_rows.iter().find(|x| x.currency == "KZT").unwrap();
        assert_eq!(kzt.rate_pair, "USD/KZT");
        assert_eq!((kzt.rate_start.as_deref(), kzt.rate_end.as_deref(), kzt.rate_delta.as_deref()),
            (Some("480.00"), Some("500.00"), Some("+20.00")));
        let eff = kzt.effect.as_deref().unwrap();
        assert!(eff.starts_with('-'), "KZT обесценился к USD: {eff}");
        assert!(!rep4.reval_rows.iter().any(|x| x.currency == "USD"));
        // доход 100 USD в валюте отчёта — без пересчёта
        assert_eq!(rep4.income_total.as_deref(), Some(format_grouped(10_000).as_str()));

        // отчёт в RUB: строку тенге показываем курсом RUB/KZT (4.80 → 5.40), а не 1/курс;
        // рубль дорожает → тенлевые остатки в рублях дешевеют
        let rep5 = build(&c, &p, &opts("RUB", false, false)).unwrap();
        let kz = rep5.reval_rows.iter().find(|x| x.currency == "KZT").unwrap();
        assert_eq!(kz.rate_pair, "RUB/KZT");
        assert_eq!((kz.rate_start.as_deref(), kz.rate_end.as_deref(), kz.rate_delta.as_deref()),
            (Some("4.80"), Some("5.40"), Some("+0.60")));
        assert!(kz.effect.as_deref().unwrap().starts_with('-'), "тенге к рублю подешевел");
        assert!(!rep5.reval_rows.iter().any(|x| x.currency == "RUB"));
    }
}

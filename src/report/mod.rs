//! Offline analysis: SQL tables, formatters and reports (PLAN-0011).

pub mod reports;
pub mod schema;

use rusqlite::types::ValueRef;
use serde::Serialize;
use serde_json::{Map, Value};

use crate::store::{Result, Store};

/// A named result table.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Table {
    pub name: String,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
}

impl Table {
    pub fn new(name: &str, columns: &[&str]) -> Self {
        Self {
            name: name.to_string(),
            columns: columns.iter().map(|c| c.to_string()).collect(),
            rows: Vec::new(),
        }
    }

    /// Prepend a constant column (e.g. `project` when aggregating group roots).
    pub fn with_leading(mut self, column: &str, value: &str) -> Self {
        self.columns.insert(0, column.to_string());
        for r in &mut self.rows {
            r.insert(0, Value::String(value.to_string()));
        }
        self
    }

    /// Append the rows of `other` (same columns).
    pub fn extend(&mut self, other: Table) {
        if self.columns.is_empty() {
            self.columns = other.columns;
        }
        self.rows.extend(other.rows);
    }
}

fn to_json(value: ValueRef<'_>) -> Value {
    match value {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => Value::from(i),
        ValueRef::Real(f) => serde_json::Number::from_f64(f).map_or(Value::Null, Value::Number),
        ValueRef::Text(t) => Value::String(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(b) => Value::String(format!("<{} bytes>", b.len())),
    }
}

/// Run `sql` with positional `params` and collect the result.
pub fn query(
    store: &Store,
    name: &str,
    sql: &str,
    params: &[&dyn rusqlite::ToSql],
) -> Result<Table> {
    let mut stmt = store.connection().prepare(sql)?;
    let columns: Vec<String> = stmt.column_names().map(|c| c.to_string()).collect();
    let n = columns.len();
    let mut rows = stmt.query(params)?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let mut row = Vec::with_capacity(n);
        for i in 0..n {
            row.push(to_json(r.get_ref(i)?));
        }
        out.push(row);
    }
    Ok(Table {
        name: name.to_string(),
        columns,
        rows: out,
    })
}

pub fn cell(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Number(n) => {
            if let Some(f) = n.as_f64().filter(|_| n.is_f64()) {
                let r = (f * 100.0).round() / 100.0;
                if r.fract() == 0.0 {
                    format!("{r:.0}")
                } else {
                    format!("{r}")
                }
            } else {
                n.to_string()
            }
        }
        other => other.to_string(),
    }
}

/// Human-readable tables, each with a title line.
pub fn render_text(tables: &[Table]) -> String {
    let mut out = Vec::new();
    for t in tables {
        if tables.len() > 1 || !t.name.is_empty() {
            out.push(format!("== {} ({} rows)", t.name, t.rows.len()));
        }
        let headers: Vec<&str> = t.columns.iter().map(String::as_str).collect();
        let rows: Vec<Vec<String>> = t
            .rows
            .iter()
            .map(|r| r.iter().map(|v| cell(v).replace('\n', " ")).collect())
            .collect();
        out.push(crate::output::table(&headers, &rows).trim_end().to_string());
        out.push(String::new());
    }
    out.join("\n").trim_end().to_string()
}

fn csv_field(text: &str) -> String {
    if text.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_string()
    }
}

/// RFC 4180 CSV; multiple tables are separated by `# name` lines and a blank line.
pub fn render_csv(tables: &[Table]) -> String {
    let mut out = String::new();
    for (i, t) in tables.iter().enumerate() {
        if tables.len() > 1 {
            if i > 0 {
                out.push('\n');
            }
            out.push_str(&format!("# {}\n", t.name));
        }
        out.push_str(
            &t.columns
                .iter()
                .map(|c| csv_field(c))
                .collect::<Vec<_>>()
                .join(","),
        );
        out.push('\n');
        for r in &t.rows {
            out.push_str(
                &r.iter()
                    .map(|v| csv_field(&cell(v)))
                    .collect::<Vec<_>>()
                    .join(","),
            );
            out.push('\n');
        }
    }
    out
}

/// JSON: `{table: [{column: value}]}` (or a bare array for a single unnamed table).
pub fn render_json(tables: &[Table]) -> Value {
    let to_objs = |t: &Table| -> Value {
        Value::Array(
            t.rows
                .iter()
                .map(|r| {
                    let mut m = Map::new();
                    for (c, v) in t.columns.iter().zip(r) {
                        m.insert(c.clone(), v.clone());
                    }
                    Value::Object(m)
                })
                .collect(),
        )
    };
    if tables.len() == 1 && tables[0].name.is_empty() {
        return to_objs(&tables[0]);
    }
    let mut m = Map::new();
    for t in tables {
        m.insert(t.name.clone(), to_objs(t));
    }
    Value::Object(m)
}

/// Percentile (nearest-rank on sorted values), `percent` in 0..=100.
pub fn percentile(values: &[f64], percent: f64) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut v: Vec<f64> = values.iter().copied().filter(|x| x.is_finite()).collect();
    if v.is_empty() {
        return None;
    }
    v.sort_by(|a, b| a.partial_cmp(b).expect("finite"));
    let rank = ((percent / 100.0) * (v.len() as f64)).ceil().max(1.0) as usize;
    Some(v[rank.min(v.len()) - 1])
}

pub fn median(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut v: Vec<f64> = values.to_vec();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = v.len();
    Some(if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    })
}

pub fn number(value: Option<f64>) -> Value {
    value
        .and_then(|x| serde_json::Number::from_f64((x * 100.0).round() / 100.0))
        .map_or(Value::Null, Value::Number)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_and_medians_are_exact() {
        let v = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0];
        assert_eq!(median(&v), Some(5.5));
        assert_eq!(percentile(&v, 90.0), Some(9.0));
        assert_eq!(percentile(&[4.0], 90.0), Some(4.0));
        assert_eq!(median(&[]), None);
        assert_eq!(median(&[3.0, 1.0, 2.0]), Some(2.0));
    }

    #[test]
    fn csv_quotes_only_where_needed() {
        let mut t = Table::new("x", &["a", "b"]);
        t.rows
            .push(vec![Value::from("x, y"), Value::from("say \"hi\"")]);
        t.rows.push(vec![Value::Null, serde_json::json!(1.5)]);
        assert_eq!(render_csv(&[t]), "a,b\n\"x, y\",\"say \"\"hi\"\"\"\n,1.5\n");
        assert_eq!(cell(&serde_json::json!(2.0)), "2");
        assert_eq!(cell(&serde_json::json!(2.345)), "2.35");
    }

    #[test]
    fn one_unnamed_table_is_an_array_and_named_ones_an_object() {
        let mut t = Table::new("", &["a"]);
        t.rows.push(vec![Value::from(1)]);
        assert_eq!(
            render_json(std::slice::from_ref(&t)),
            serde_json::json!([{"a": 1}])
        );
        t.name = "t".into();
        assert_eq!(render_json(&[t]), serde_json::json!({"t": [{"a": 1}]}));
    }
}

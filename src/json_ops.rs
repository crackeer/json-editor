use serde::Serialize;
use serde_json::Value;

/// 一次 JSON 文本校验的结果。
#[derive(Clone, Debug, PartialEq)]
pub enum Validation {
    /// 空文本或只有空白字符。
    Empty,
    /// 合法 JSON，附带行数与字符数。
    Valid { line_count: usize, char_count: usize },
    /// 非法 JSON，行列均为 1 起始。
    Invalid {
        line: usize,
        column: usize,
        message: String,
    },
}

/// 去掉 serde_json 错误信息末尾重复的 " at line X column Y"。
fn error_message(err: &serde_json::Error) -> String {
    let raw = err.to_string();
    raw.split(" at line ").next().unwrap_or(&raw).to_string()
}

fn invalid(err: serde_json::Error) -> Validation {
    Validation::Invalid {
        line: err.line(),
        column: err.column(),
        message: error_message(&err),
    }
}

/// 校验 JSON 文本。
pub fn validate(text: &str) -> Validation {
    if text.trim().is_empty() {
        return Validation::Empty;
    }

    match serde_json::from_str::<Value>(text) {
        Ok(_) => Validation::Valid {
            line_count: text.lines().count().max(1),
            char_count: text.chars().count(),
        },
        Err(err) => invalid(err),
    }
}

/// 格式化为 4 空格缩进；键顺序与数字写法由 serde_json 特性保留。
pub fn format_json(text: &str) -> Result<String, Validation> {
    let value: Value = serde_json::from_str(text).map_err(invalid)?;
    pretty_print(&value)
}

fn pretty_print(value: &Value) -> Result<String, Validation> {
    let mut buffer = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(b"    ");
    let mut serializer = serde_json::Serializer::with_formatter(&mut buffer, formatter);
    value.serialize(&mut serializer).map_err(invalid)?;

    String::from_utf8(buffer).map_err(|err| Validation::Invalid {
        line: 0,
        column: 0,
        message: err.to_string(),
    })
}

/// 压缩成单行紧凑 JSON。
pub fn compress_json(text: &str) -> Result<String, Validation> {
    let value: Value = serde_json::from_str(text).map_err(invalid)?;
    serde_json::to_string(&value).map_err(invalid)
}

/// 表格化的 JSON 数据：表头 + 数据行，单元格均为字符串。
#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

impl Table {
    pub fn is_empty(&self) -> bool {
        self.headers.is_empty() && self.rows.is_empty()
    }
}

/// 把 JSON 转成表格：对象数组按并集表头展开，其余形态退化为单列/单行。
pub fn json_to_table(text: &str) -> Result<Table, Validation> {
    let value: Value = serde_json::from_str(text).map_err(invalid)?;

    let table = match &value {
        Value::Array(items) if items.is_empty() => Table {
            headers: Vec::new(),
            rows: Vec::new(),
        },
        Value::Array(items) if items.iter().all(|item| item.is_object()) => {
            let mut headers: Vec<String> = Vec::new();
            for item in items {
                if let Value::Object(map) = item {
                    for key in map.keys() {
                        if !headers.iter().any(|header| header == key) {
                            headers.push(key.clone());
                        }
                    }
                }
            }
            let rows = items
                .iter()
                .map(|item| {
                    headers
                        .iter()
                        .map(|header| cell_text(item.get(header)))
                        .collect()
                })
                .collect();
            Table { headers, rows }
        }
        Value::Array(items) => Table {
            headers: vec!["value".to_string()],
            rows: items.iter().map(|item| vec![cell_text(Some(item))]).collect(),
        },
        Value::Object(map) => Table {
            headers: map.keys().cloned().collect(),
            rows: vec![map.values().map(|v| cell_text(Some(v))).collect()],
        },
        other => Table {
            headers: vec!["value".to_string()],
            rows: vec![vec![cell_text(Some(other))]],
        },
    };

    Ok(table)
}

fn cell_text(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Bool(flag)) => flag.to_string(),
        Some(Value::Number(number)) => number.to_string(),
        // 嵌套对象/数组以一整行 JSON 呈现。
        Some(other) => other.to_string(),
    }
}

/// 生成 RFC 4180 CSV 文本（不含 BOM）。
pub fn to_csv(table: &Table) -> String {
    let mut output = String::new();
    if !table.headers.is_empty() {
        output.push_str(&join_row(&table.headers));
        output.push('\n');
    }
    for row in &table.rows {
        output.push_str(&join_row(row));
        output.push('\n');
    }
    output
}

fn join_row(cells: &[String]) -> String {
    cells
        .iter()
        .map(|cell| escape_csv(cell))
        .collect::<Vec<_>>()
        .join(",")
}

fn escape_csv(cell: &str) -> String {
    if cell.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", cell.replace('"', "\"\""))
    } else {
        cell.to_string()
    }
}

/// 生成 Markdown 表格。
pub fn to_markdown(table: &Table) -> String {
    if table.headers.is_empty() {
        return String::new();
    }

    let mut output = String::new();

    output.push('|');
    for header in &table.headers {
        output.push(' ');
        output.push_str(&escape_markdown(header));
        output.push_str(" |");
    }
    output.push('\n');
    output.push('|');
    for _ in &table.headers {
        output.push_str(" --- |");
    }
    output.push('\n');

    for row in &table.rows {
        output.push('|');
        for cell in row {
            output.push(' ');
            output.push_str(&escape_markdown(cell));
            output.push_str(" |");
        }
        output.push('\n');
    }

    output
}

fn escape_markdown(cell: &str) -> String {
    cell.replace('|', "\\|").replace(['\n', '\r'], "<br>")
}

/// 解析 CSV（首行为表头），跳过全空行并补齐列数。
pub fn parse_csv(text: &str) -> Result<Table, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(text.as_bytes());

    let mut records: Vec<Vec<String>> = Vec::new();
    for record in reader.records() {
        let record = record.map_err(|err| err.to_string())?;
        let row: Vec<String> = record.iter().map(|cell| cell.to_string()).collect();
        if row.iter().all(|cell| cell.trim().is_empty()) {
            continue;
        }
        records.push(row);
    }

    let mut rows = records.into_iter();
    let Some(headers) = rows.next() else {
        return Ok(Table {
            headers: Vec::new(),
            rows: Vec::new(),
        });
    };

    let width = headers.len();
    let rows = rows
        .map(|mut row| {
            row.resize(width, String::new());
            row
        })
        .collect();

    Ok(Table { headers, rows })
}

/// 把表格转成对象数组形式的 JSON（4 空格缩进）。
pub fn table_to_json(table: &Table) -> Result<String, String> {
    let items: Vec<Value> = table
        .rows
        .iter()
        .map(|row| {
            let mut map = serde_json::Map::new();
            for (index, header) in table.headers.iter().enumerate() {
                let cell = row.get(index).map(|cell| cell.as_str()).unwrap_or("");
                map.insert(header.clone(), cell_to_value(cell));
            }
            Value::Object(map)
        })
        .collect();

    pretty_print(&Value::Array(items)).map_err(|validation| match validation {
        Validation::Invalid { message, .. } => message,
        _ => "序列化失败".to_string(),
    })
}

fn cell_to_value(text: &str) -> Value {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Value::Null;
    }

    // 只有与规范写法完全一致时才转成数字，避免 "007"、"1.50" 这类内容被改写。
    if let Ok(int) = trimmed.parse::<i64>() {
        if int.to_string() == trimmed {
            return Value::from(int);
        }
    }
    if let Ok(float) = trimmed.parse::<f64>() {
        if float.to_string() == trimmed {
            if let Some(number) = serde_json::Number::from_f64(float) {
                return Value::Number(number);
            }
        }
    }

    match trimmed {
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        _ => Value::String(text.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_text_is_empty_document() {
        assert_eq!(validate(""), Validation::Empty);
        assert_eq!(validate("  \n\t "), Validation::Empty);
    }

    #[test]
    fn valid_json_reports_size() {
        let result = validate("{\n  \"a\": 1\n}");
        assert_eq!(
            result,
            Validation::Valid {
                line_count: 3,
                char_count: 12
            }
        );
    }

    #[test]
    fn invalid_json_reports_one_based_position() {
        match validate("{\"a\":1,}") {
            Validation::Invalid { line, column, .. } => {
                assert_eq!(line, 1);
                assert!(column > 1, "column should point past the comma: {column}");
            }
            other => panic!("expected invalid, got {other:?}"),
        }
    }

    #[test]
    fn format_keeps_key_order_and_uses_four_spaces() {
        let formatted = format_json(r#"{"b":1,"a":[1,2]}"#).unwrap();
        assert_eq!(
            formatted,
            "{\n    \"b\": 1,\n    \"a\": [\n        1,\n        2\n    ]\n}"
        );
    }

    #[test]
    fn compress_removes_all_whitespace() {
        let compressed = compress_json("{\n  \"b\": 1,\n  \"a\": [1, 2]\n}").unwrap();
        assert_eq!(compressed, r#"{"b":1,"a":[1,2]}"#);
    }

    #[test]
    fn large_integers_keep_every_digit() {
        let formatted = format_json(r#"{"n":9007199254740993}"#).unwrap();
        assert!(formatted.contains("9007199254740993"), "{formatted}");
    }

    #[test]
    fn unicode_content_round_trips() {
        let compressed = compress_json(r#"{ "名": "中文" }"#).unwrap();
        assert_eq!(compressed, r#"{"名":"中文"}"#);
    }

    #[test]
    fn format_rejects_invalid_json() {
        assert!(format_json("{\"a\":}").is_err());
        assert!(compress_json("").is_err());
    }

    #[test]
    fn json_array_of_objects_becomes_table() {
        let table = json_to_table(r#"[{"a":1,"b":"x"},{"a":2,"c":true}]"#).unwrap();
        assert_eq!(table.headers, vec!["a", "b", "c"]);
        assert_eq!(
            table.rows,
            vec![
                vec!["1".to_string(), "x".to_string(), String::new()],
                vec!["2".to_string(), String::new(), "true".to_string()],
            ]
        );
    }

    #[test]
    fn json_object_becomes_single_row() {
        let table = json_to_table(r#"{"a":1,"b":[1,2]}"#).unwrap();
        assert_eq!(table.headers, vec!["a", "b"]);
        assert_eq!(table.rows, vec![vec!["1".to_string(), "[1,2]".to_string()]]);
    }

    #[test]
    fn empty_array_has_no_rows() {
        assert!(json_to_table("[]").unwrap().is_empty());
    }

    #[test]
    fn csv_escapes_special_characters() {
        let table = Table {
            headers: vec!["a".to_string(), "b".to_string()],
            rows: vec![vec!["x,y".to_string(), "he said \"hi\"".to_string()]],
        };
        assert_eq!(to_csv(&table), "a,b\n\"x,y\",\"he said \"\"hi\"\"\"\n");
    }

    #[test]
    fn markdown_uses_table_syntax() {
        let table = json_to_table(r#"[{"a":1,"b":"x"},{"a":2}]"#).unwrap();
        assert_eq!(
            to_markdown(&table),
            "| a | b |\n| --- | --- |\n| 1 | x |\n| 2 |  |\n"
        );
    }

    #[test]
    fn markdown_escapes_pipes_and_newlines() {
        let table = json_to_table(r#"{"k":"a|b\nc"}"#).unwrap();
        assert_eq!(
            to_markdown(&table),
            "| k |\n| --- |\n| a\\|b<br>c |\n"
        );
    }

    #[test]
    fn parse_csv_handles_quotes_and_blank_rows() {
        let table = parse_csv("a,b\n1,\"x,y\"\n\n2,\"he said \"\"hi\"\"\"\n").unwrap();
        assert_eq!(table.headers, vec!["a", "b"]);
        assert_eq!(
            table.rows,
            vec![
                vec!["1".to_string(), "x,y".to_string()],
                vec!["2".to_string(), "he said \"hi\"".to_string()],
            ]
        );
    }

    #[test]
    fn table_to_json_infers_types_but_keeps_leading_zeros() {
        let table = Table {
            headers: vec![
                "id".to_string(),
                "name".to_string(),
                "ok".to_string(),
                "blank".to_string(),
            ],
            rows: vec![vec![
                "007".to_string(),
                "张三".to_string(),
                "true".to_string(),
                String::new(),
            ]],
        };
        let json = table_to_json(&table).unwrap();
        assert!(json.contains("\"id\": \"007\""), "{json}");
        assert!(json.contains("\"ok\": true"), "{json}");
        assert!(json.contains("\"blank\": null"), "{json}");
    }

    #[test]
    fn csv_round_trip_preserves_values() {
        let table = Table {
            headers: vec!["a".to_string(), "b".to_string()],
            rows: vec![vec!["1".to_string(), "x,y".to_string()]],
        };
        let parsed = parse_csv(&to_csv(&table)).unwrap();
        assert_eq!(parsed, table);
    }
}
/// SQL 生成模式。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SqlMode {
    Insert,
    Update,
}

/// 根据表格数据生成 INSERT / UPDATE 语句（UPDATE 支持多个 WHERE 字段）。
pub fn to_sql(
    table: &Table,
    table_name: &str,
    mode: SqlMode,
    where_columns: &[String],
) -> Result<String, String> {
    if table.headers.is_empty() {
        return Err("没有可用的列".to_string());
    }
    let name = table_name.trim();
    if name.is_empty() {
        return Err("请填写表名".to_string());
    }

    match mode {
        SqlMode::Insert => Ok(insert_sql(table, name)),
        SqlMode::Update => update_sql(table, name, where_columns),
    }
}

fn insert_sql(table: &Table, table_name: &str) -> String {
    let columns = table.headers.join(", ");
    if table.rows.is_empty() {
        return format!("-- 没有数据行\nINSERT INTO {table_name} ({columns}) VALUES ();\n");
    }

    let mut output = format!("INSERT INTO {table_name} ({columns}) VALUES\n");
    let total = table.rows.len();
    for (index, row) in table.rows.iter().enumerate() {
        let values = row
            .iter()
            .map(|cell| sql_literal(cell))
            .collect::<Vec<_>>()
            .join(", ");
        output.push_str("    (");
        output.push_str(&values);
        output.push(')');
        output.push(if index + 1 < total { ',' } else { ';' });
        output.push('\n');
    }
    output
}

fn update_sql(table: &Table, table_name: &str, where_columns: &[String]) -> Result<String, String> {
    if where_columns.is_empty() {
        return Err("请至少选择一个 WHERE 字段".to_string());
    }

    let mut where_indexes = Vec::new();
    for column in where_columns {
        match table.headers.iter().position(|header| header == column) {
            Some(index) => where_indexes.push(index),
            None => return Err(format!("JSON 中没有 WHERE 字段「{column}」")),
        }
    }

    if table.rows.is_empty() {
        return Err("没有数据行".to_string());
    }

    let set_columns: Vec<(usize, &String)> = table
        .headers
        .iter()
        .enumerate()
        .filter(|(index, _)| !where_indexes.contains(index))
        .collect();
    if set_columns.is_empty() {
        return Err("除了 WHERE 字段之外没有可更新的列".to_string());
    }

    let mut output = String::new();
    for row in &table.rows {
        let mut conditions = Vec::new();
        for (column, index) in where_columns.iter().zip(where_indexes.iter()) {
            let value = row.get(*index).map(|cell| cell.as_str()).unwrap_or("");
            if value.trim().is_empty() {
                return Err(format!("存在 WHERE 字段「{column}」为空的数据行"));
            }
            conditions.push(format!("{column} = {}", sql_literal(value)));
        }

        let assignments = set_columns
            .iter()
            .map(|(index, header)| {
                let value = row.get(*index).map(|cell| cell.as_str()).unwrap_or("");
                format!("{header} = {}", sql_literal(value))
            })
            .collect::<Vec<_>>()
            .join(", ");

        output.push_str(&format!(
            "UPDATE {table_name} SET {assignments} WHERE {};\n",
            conditions.join(" AND ")
        ));
    }

    Ok(output)
}

fn sql_literal(cell: &str) -> String {
    let trimmed = cell.trim();
    if trimmed.is_empty() {
        return "NULL".to_string();
    }

    if let Ok(int) = trimmed.parse::<i64>() {
        if int.to_string() == trimmed {
            return int.to_string();
        }
    }
    if let Ok(float) = trimmed.parse::<f64>() {
        if float.to_string() == trimmed {
            return float.to_string();
        }
    }

    match trimmed {
        "true" => "TRUE".to_string(),
        "false" => "FALSE".to_string(),
        _ => format!("'{}'", cell.replace('\'', "''")),
    }
}

#[cfg(test)]
mod sql_tests {
    use super::*;

    #[test]
    fn insert_sql_renders_literals() {
        let table = json_to_table(r#"[{"id":1,"name":"O'Brien","ok":true,"note":null}]"#).unwrap();
        let sql = to_sql(&table, "users", SqlMode::Insert, &[]).unwrap();
        assert_eq!(
            sql,
            "INSERT INTO users (id, name, ok, note) VALUES\n    (1, 'O''Brien', TRUE, NULL);\n"
        );
    }

    #[test]
    fn update_sql_uses_where_column() {
        let table = json_to_table(r#"[{"id":7,"name":"x"}]"#).unwrap();
        let sql = to_sql(&table, "users", SqlMode::Update, &["id".to_string()]).unwrap();
        assert_eq!(sql, "UPDATE users SET name = 'x' WHERE id = 7;\n");
    }

    #[test]
    fn update_sql_supports_multiple_where_columns() {
        let table =
            json_to_table(r#"[{"id":7,"type":"vip","name":"x","city":"sh"}]"#).unwrap();
        let sql = to_sql(
            &table,
            "users",
            SqlMode::Update,
            &["id".to_string(), "type".to_string()],
        )
        .unwrap();
        assert_eq!(
            sql,
            "UPDATE users SET name = 'x', city = 'sh' WHERE id = 7 AND type = 'vip';\n"
        );
    }

    #[test]
    fn update_sql_rejects_missing_where_column() {
        let table = json_to_table(r#"[{"id":7,"name":"x"}]"#).unwrap();
        assert!(to_sql(&table, "users", SqlMode::Update, &["uuid".to_string()]).is_err());
        assert!(to_sql(&table, "users", SqlMode::Update, &[]).is_err());
    }
}

/// 递归解码本身是 JSON 字符串的值，返回解码后的文本与被解码的位置数。
pub fn decode_json_strings(text: &str) -> Result<(String, usize), Validation> {
    let value: Value = serde_json::from_str(text).map_err(invalid)?;
    let mut decoded_count = 0;
    let decoded = decode_value(&value, &mut decoded_count);
    let output = pretty_print(&decoded)?;
    Ok((output, decoded_count))
}

fn decode_value(value: &Value, decoded_count: &mut usize) -> Value {
    match value {
        Value::String(text) => {
            let trimmed = text.trim();
            let looks_like_json = (trimmed.starts_with('{') && trimmed.ends_with('}'))
                || (trimmed.starts_with('[') && trimmed.ends_with(']'));
            if looks_like_json {
                if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
                    if parsed.is_object() || parsed.is_array() {
                        *decoded_count += 1;
                        return decode_value(&parsed, decoded_count);
                    }
                }
            }
            value.clone()
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| decode_value(item, decoded_count))
                .collect(),
        ),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, item)| (key.clone(), decode_value(item, decoded_count)))
                .collect(),
        ),
        other => other.clone(),
    }
}

#[cfg(test)]
mod decode_tests {
    use super::*;

    #[test]
    fn decodes_nested_json_strings_recursively() {
        let text = r#"{"payload":"{\"a\":1,\"b\":\"[1,2]\"}","name":"x","plain":"hello"}"#;
        let (decoded, count) = decode_json_strings(text).unwrap();
        assert_eq!(count, 2, "{decoded}");

        let value: Value = serde_json::from_str(&decoded).unwrap();
        assert_eq!(value["payload"]["a"], 1);
        assert_eq!(value["payload"]["b"][0], 1);
        assert_eq!(value["name"], "x");
        assert_eq!(value["plain"], "hello");
    }

    #[test]
    fn leaves_non_json_strings_untouched() {
        let text = r#"{"a":"{not json}","b":123}"#;
        let (decoded, count) = decode_json_strings(text).unwrap();
        assert_eq!(count, 0);
        let value: Value = serde_json::from_str(&decoded).unwrap();
        assert_eq!(value["a"], "{not json}");
    }
}

/// 把整份 JSON 压缩后序列化成单个 JSON 字符串字面量。
pub fn encode_to_json_string(text: &str) -> Result<String, Validation> {
    let value: Value = serde_json::from_str(text).map_err(invalid)?;
    let compact = serde_json::to_string(&value).map_err(invalid)?;
    serde_json::to_string(&Value::String(compact)).map_err(invalid)
}

#[cfg(test)]
mod encode_tests {
    use super::*;

    #[test]
    fn encodes_document_into_json_string() {
        let encoded = encode_to_json_string(r#"{"a": 1, "b": [2, 3]}"#).unwrap();
        assert_eq!(encoded, r#""{\"a\":1,\"b\":[2,3]}""#);
    }

    #[test]
    fn encode_then_decode_round_trips() {
        let encoded = encode_to_json_string(r#"{"a":1}"#).unwrap();
        let (decoded, count) = decode_json_strings(&encoded).unwrap();
        assert_eq!(count, 1);
        assert_eq!(
            serde_json::from_str::<Value>(&decoded).unwrap(),
            serde_json::json!({ "a": 1 })
        );
    }
}

/// 把 YAML 文本转换为格式化 JSON。
pub fn yaml_to_json(text: &str) -> Result<String, String> {
    let value: Value = serde_yml::from_str(text).map_err(|err| err.to_string())?;
    pretty_print(&value).map_err(|err| match err {
        Validation::Invalid { message, .. } => message,
        _ => "转换为 JSON 失败".to_string(),
    })
}

#[cfg(test)]
mod yaml_tests {
    use super::*;

    #[test]
    fn converts_yaml_to_json() {
        let yaml = "name: demo\nitems:\n  - id: 1\n    tags: [a, b]\n";
        let json = yaml_to_json(yaml).unwrap();
        let value: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["name"], "demo");
        assert_eq!(value["items"][0]["id"], 1);
        assert_eq!(value["items"][0]["tags"][1], "b");
    }

    #[test]
    fn reports_invalid_yaml() {
        assert!(yaml_to_json("a: [1, 2").is_err());
    }
}

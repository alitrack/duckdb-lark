//! Restricted Bitable v1 records/search body. Pagination belongs to Reader.
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Query {
    #[serde(skip_serializing_if = "Option::is_none")]
    field_names: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    filter: Option<Filter>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sort: Option<Vec<Sort>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    view_id: Option<String>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Sort {
    field_name: String,
    desc: bool,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Filter {
    conjunction: String,
    conditions: Vec<Condition>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Condition {
    field_name: String,
    operator: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    value: Option<Vec<String>>,
}
fn name(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 1024 && !s.contains('\0')
}
impl Condition {
    fn valid(&self) -> bool {
        let values = self.value.as_deref().unwrap_or_default();
        name(&self.field_name)
            && match self.operator.as_str() {
                "isEmpty" | "isNotEmpty" => values.is_empty(),
                "is" | "isNot" | "contains" | "doesNotContain" | "isGreater" | "isGreaterEqual"
                | "isLess" | "isLessEqual" | "in" | "like" => {
                    !values.is_empty() && values.iter().all(|v| !v.is_empty() && !v.contains('\0'))
                }
                _ => false,
            }
    }
}
pub(super) struct Search {
    pub body: Vec<u8>,
    pub fields: Vec<String>,
}
impl Search {
    pub fn parse(s: &str) -> Result<Self, String> {
        const BAD: &str = "invalid Base search options";
        if s.len() > 65536 {
            return Err("Base search exceeds 64 KiB".into());
        }
        let query: Query = serde_json::from_str(s).map_err(|_| BAD)?;
        // Reject positional struct arrays and explicit nulls instead of broadening a query.
        let json: serde_json::Value = serde_json::from_str(s).map_err(|_| BAD)?;
        if serde_json::to_value(&query).map_err(|_| BAD)? != json
            || json.as_object().is_none_or(|m| m.is_empty())
        {
            return Err(BAD.into());
        }
        if query.view_id.as_ref().is_some_and(|id| {
            !super::valid_id(id) || query.filter.is_some() || query.sort.is_some()
        }) {
            return Err("invalid Base view_id or combination with filter/sort".into());
        }
        if let Some(f) = &query.filter {
            if !matches!(f.conjunction.as_str(), "and" | "or")
                || !(1..=50).contains(&f.conditions.len())
                || !f.conditions.iter().all(Condition::valid)
            {
                return Err("invalid Base search filter".into());
            }
        }
        let mut seen = HashSet::new();
        if let Some(sort) = &query.sort {
            if !(1..=10).contains(&sort.len())
                || !sort
                    .iter()
                    .all(|k| name(&k.field_name) && seen.insert(&k.field_name))
            {
                return Err("invalid Base search sort".into());
            }
        }
        let mut seen = HashSet::new();
        if let Some(fields) = &query.field_names {
            if !(1..=512).contains(&fields.len())
                || !fields.iter().all(|k| name(k) && seen.insert(k))
            {
                return Err("invalid Base search field_names".into());
            }
        }
        Ok(Self {
            body: s.as_bytes().to_vec(),
            fields: query.field_names.unwrap_or_default(),
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_ambiguous() {
        for bad in [
            "{}",
            "[]",
            r#"{"view_id":"v","filter":null}"#,
            r#"{"view_id":"v","view_id":"w"}"#,
            r#"{"view_id":"v","filter":{"conjunction":"or","conditions":[]}}"#,
            r#"{"field_names":["x","x"]}"#,
            r#"{"sort":[["x",true]]}"#,
            r#"{"page_token":"leak"}"#,
            r#"{"filter":{"conjunction":"and","conditions":[{"field_name":"f","operator":"is"}]}}"#,
        ] {
            assert!(Search::parse(bad).is_err(), "{bad}")
        }
    }
    #[test]
    fn accepted() {
        for good in [
            r#"{"field_names":["a"],"view_id":"vewA"}"#,
            r#"{"filter":{"conjunction":"or","conditions":[{"field_name":"a","operator":"isEmpty"},{"field_name":"n","operator":"isGreater","value":["10"]}]}}"#,
        ] {
            assert_eq!(Search::parse(good).unwrap().body, good.as_bytes())
        }
    }
    #[test]
    fn limits() {
        assert!(Search::parse(&" ".repeat(65537)).is_err());
        let names: Vec<_> = (0..513).map(|i| i.to_string()).collect();
        assert!(Search::parse(&serde_json::json!({"field_names":names}).to_string()).is_err())
    }
}

//! ServiceNow REST (Table API) access with the browser session, and interpretation of records.

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::Value;

use crate::config::{Config, Session};

#[derive(Debug)]
pub enum ApiError {
    /// Session expired or invalid: log in again.
    Unauthorized,
    /// Logged in, but not allowed to read the table.
    Forbidden(String),
    Other(String),
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::Unauthorized => write!(f, "session expired"),
            ApiError::Forbidden(m) => write!(f, "access denied: {m}"),
            ApiError::Other(m) => write!(f, "{m}"),
        }
    }
}

pub struct Client {
    agent: ureq::Agent,
    pub session: Session,
    dirty: bool,
}

impl Client {
    pub fn new(session: Session) -> Client {
        let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(30)).redirects(0).build();
        Client { agent, session, dirty: false }
    }

    /// Sends a request with the session; returns the JSON body. Cookie updates from the
    /// response are applied to the session and flagged in `dirty`.
    fn send(&mut self, req: ureq::Request, body: Option<Value>) -> Result<Value, ApiError> {
        let req = req
            .set("Accept", "application/json")
            .set("Cookie", &self.session.cookie_header())
            .set("X-UserToken", &self.session.token);
        let resp = match body {
            Some(b) => req.send_json(b),
            None => req.call(),
        };
        let resp = match resp {
            Ok(r) => r,
            Err(ureq::Error::Status(401, _)) => return Err(ApiError::Unauthorized),
            Err(ureq::Error::Status(403, r)) => {
                let body: Value = r.into_json().unwrap_or_default();
                let msg = body["error"]["detail"].as_str().or(body["error"]["message"].as_str()).unwrap_or("HTTP 403").to_string();
                return Err(ApiError::Forbidden(msg));
            }
            // A redirect means the instance sent us to the login page.
            Err(ureq::Error::Status(301..=303 | 307 | 308, _)) => return Err(ApiError::Unauthorized),
            Err(ureq::Error::Status(code, r)) => {
                let body: Value = r.into_json().unwrap_or_default();
                let msg = body["error"]["message"].as_str().unwrap_or("").to_string();
                return Err(ApiError::Other(format!("HTTP {code} {msg}")));
            }
            Err(e) => return Err(ApiError::Other(e.to_string())),
        };
        for h in resp.all("set-cookie") {
            self.dirty |= self.session.apply_set_cookie(h);
        }
        if !resp.content_type().contains("json") {
            return Err(ApiError::Unauthorized);
        }
        resp.into_json().map_err(|e| ApiError::Other(e.to_string()))
    }

    fn table(&mut self, cfg: &Config, table: &str, query: &str, limit: u32) -> Result<Vec<Value>, ApiError> {
        let req = self
            .agent
            .get(&format!("{}/api/now/table/{table}", cfg.instance))
            .query("sysparm_query", query)
            .query("sysparm_limit", &limit.to_string())
            .query("sysparm_display_value", "all")
            .query("sysparm_exclude_reference_link", "true");
        let body = self.send(req, None)?;
        Ok(body["result"].as_array().cloned().unwrap_or_default())
    }

    /// Reads the configured notification table; returns the raw records (sysparm_display_value=all).
    /// The bool says whether the session cookies changed and should be saved.
    pub fn fetch(&mut self, cfg: &Config) -> Result<(Vec<Value>, bool), ApiError> {
        let records = self.table(cfg, &cfg.table, &cfg.query, cfg.limit)?;
        Ok((records, std::mem::take(&mut self.dirty)))
    }

    /// Number of unread Sidebar discussions (the badge of the Sidebar icon).
    pub fn sidebar_unread(&mut self, cfg: &Config) -> Result<u32, ApiError> {
        let req = self.agent.post(&format!("{}/api/now/graphql", cfg.instance));
        let body = self.send(req, Some(serde_json::json!({ "query": "query { GlideCollabChat_Query { getUnreadConversationCount } }" })))?;
        body["data"]["GlideCollabChat_Query"]["getUnreadConversationCount"].as_u64().map(|n| n as u32).ok_or_else(|| {
            ApiError::Other(format!("Sidebar: {}", body["errors"][0]["message"].as_str().unwrap_or("unexpected GraphQL response")))
        })
    }

    /// Sidebar discussions most recently written to by someone else.
    pub fn recent_chats(&mut self, cfg: &Config) -> Result<Vec<Chat>, ApiError> {
        let q = "sys_updated_by!=javascript:gs.getUserName()^ORDERBYDESCsys_updated_on";
        Ok(self.table(cfg, "sys_cs_collab_chat", q, 15)?.iter().map(|r| Chat::from_record(r, &cfg.instance)).filter(|c| !c.id.is_empty()).collect())
    }

    /// Takes the "cookies changed" flag.
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }
}

/// Reads the CSRF token (g_ck) from the Next Experience start page with the session cookies.
/// None when the page redirects (not signed in) or contains no token.
pub fn fetch_token(cfg: &Config, session: &Session) -> Option<String> {
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(30)).redirects(0).build();
    let resp = agent.get(&format!("{}/now/nav/ui/home", cfg.instance)).set("Cookie", &session.cookie_header()).call().ok()?;
    if resp.status() != 200 {
        return None;
    }
    parse_g_ck(&resp.into_string().ok()?)
}

/// Finds `g_ck = '...'` / `"g_ck": "..."` in a page.
fn parse_g_ck(html: &str) -> Option<String> {
    let mut rest = html;
    while let Some(i) = rest.find("g_ck") {
        rest = &rest[i + 4..];
        let after = rest.trim_start_matches(['\'', '"', ' ', '\t']);
        let Some(after) = after.strip_prefix(['=', ':']) else { continue };
        let after = after.trim_start();
        let Some(q) = after.chars().next().filter(|c| *c == '\'' || *c == '"') else { continue };
        let token: String = after[1..].chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
        if token.len() >= 20 && after[1 + token.len()..].starts_with(q) {
            return Some(token);
        }
    }
    None
}

/// A Sidebar discussion (sys_cs_collab_chat).
#[derive(Debug, Clone, PartialEq)]
pub struct Chat {
    pub id: String,
    pub title: String,
    /// Display value of the record it belongs to, e.g. "Incident: INC0000001".
    pub document: String,
    /// Changes whenever a message is posted.
    pub updated: String,
    pub author: String,
    pub message: String,
    pub url: String,
}

impl Chat {
    pub fn from_record(rec: &Value, instance: &str) -> Chat {
        let (val, disp) = flatten(rec);
        let get = |m: &BTreeMap<String, String>, k: &str| m.get(k).cloned().unwrap_or_default();
        // System messages are stored as JSON ({"type":"System","message":"..."}).
        let raw = get(&disp, "last_sent_message");
        let message = match serde_json::from_str::<Value>(&raw) {
            Ok(v) if v["message"].is_string() => v["message"].as_str().unwrap_or("").to_string(),
            // Rich messages (record cards etc.): {"uiType": ..., "uiMetadata": {"data": "<json>"}}.
            Ok(v) if v["uiType"].is_string() => {
                let data: Value = v["uiMetadata"]["data"].as_str().and_then(|d| serde_json::from_str(d).ok()).unwrap_or_default();
                let parts: Vec<&str> = ["title", "subtitle", "description"].iter().filter_map(|k| data[*k].as_str()).filter(|s| !s.is_empty()).collect();
                if parts.is_empty() { "[card]".into() } else { format!("[{}]", parts.join(" - ")) }
            }
            _ => raw,
        };
        let mut message = strip_html(&message);
        if message.chars().count() > 300 {
            message = message.chars().take(300).collect::<String>() + "...";
        }
        // user_name is usually "first.last@company"; make it readable.
        let user = get(&val, "sys_updated_by");
        let author = user
            .split('@')
            .next()
            .unwrap_or("")
            .split(['.', '_'])
            .filter(|p| !p.is_empty())
            .map(|p| {
                let mut c = p.chars();
                c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
            })
            .collect::<Vec<_>>()
            .join(" ");
        let (table, doc) = (get(&val, "table"), get(&val, "document"));
        let url = if !table.is_empty() && doc.len() == 32 { format!("{instance}/{table}.do?sys_id={doc}") } else { format!("{instance}/now/nav/ui/home") };
        Chat {
            id: get(&val, "sys_id"),
            title: get(&disp, "title"),
            document: get(&disp, "document"),
            updated: format!("{}#{}", get(&val, "sys_updated_on"), get(&val, "sys_mod_count")),
            author,
            message,
            url,
        }
    }
}

/// A bell notification, extracted heuristically from a record (the table layout differs
/// between releases, so we look for the usual field names).
#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    pub id: String,
    pub title: String,
    pub body: String,
    pub url: String,
    /// None when the record has no read flag.
    pub unread: Option<bool>,
}

const TITLE_KEYS: &[&str] = &["message_heading", "title", "heading", "header", "subject", "short_description", "name"];
const BODY_KEYS: &[&str] = &["message", "body", "text", "description", "content", "summary"];
const URL_KEYS: &[&str] = &["route", "url", "link", "href", "action_url", "navigation_url", "target_url"];
const NESTED_KEYS: &[&str] = &["payload", "content", "data", "notification", "json"];

/// Splits a display_value=all record into (values, display values) as plain strings.
fn flatten(rec: &Value) -> (BTreeMap<String, String>, BTreeMap<String, String>) {
    let mut val = BTreeMap::new();
    let mut disp = BTreeMap::new();
    if let Some(obj) = rec.as_object() {
        for (k, v) in obj {
            let (a, b) = match v {
                Value::Object(o) if o.contains_key("value") || o.contains_key("display_value") => {
                    (scalar(&o.get("value").cloned().unwrap_or_default()), scalar(&o.get("display_value").cloned().unwrap_or_default()))
                }
                other => (scalar(other), scalar(other)),
            };
            val.insert(k.clone(), a);
            disp.insert(k.clone(), b);
        }
    }
    (val, disp)
}

fn scalar(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Looks for the first non-empty key in a JSON object, also one level deeper.
fn find_json(v: &Value, keys: &[&str]) -> Option<String> {
    let obj = v.as_object()?;
    for k in keys {
        if let Some(s) = obj.get(*k).map(scalar).filter(|s| !s.trim().is_empty() && !s.starts_with('{')) {
            return Some(s);
        }
    }
    obj.values().filter(|x| x.is_object()).find_map(|x| find_json(x, keys))
}

fn strip_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&nbsp;", " ").trim().to_string()
}

pub fn interpret(rec: &Value, instance: &str) -> Notice {
    let (val, disp) = flatten(rec);
    let nested: Vec<Value> =
        NESTED_KEYS.iter().filter_map(|k| val.get(*k)).filter_map(|s| serde_json::from_str::<Value>(s).ok()).filter(Value::is_object).collect();
    let pick = |keys: &[&str], skip: &str| -> String {
        keys.iter()
            .filter_map(|k| disp.get(*k))
            .map(|s| strip_html(s))
            .find(|s| !s.is_empty() && !s.starts_with('{') && s != skip)
            .or_else(|| nested.iter().find_map(|n| find_json(n, keys)).map(|s| strip_html(&s)).filter(|s| s != skip))
            .unwrap_or_default()
    };
    let mut title = pick(TITLE_KEYS, "");
    let body = pick(BODY_KEYS, &title);
    if title.is_empty() {
        title = "New ServiceNow notification".into();
    }

    let mut url = URL_KEYS
        .iter()
        .filter_map(|k| val.get(*k))
        .find(|s| s.starts_with('/') || s.starts_with("http"))
        .cloned()
        .or_else(|| nested.iter().find_map(|n| find_json(n, URL_KEYS)).filter(|s| s.starts_with('/') || s.starts_with("http")))
        .unwrap_or_default();
    if url.is_empty() {
        // Reference to the record the notification is about.
        let table = ["table", "document_table", "target_table", "table_name"].iter().find_map(|k| val.get(*k).filter(|s| !s.is_empty()));
        let doc = ["document", "document_id", "target", "record", "sys_id_ref"].iter().find_map(|k| val.get(*k).filter(|s| s.len() == 32));
        if let (Some(t), Some(d)) = (table, doc) {
            url = format!("/{t}.do?sys_id={d}");
        }
    }
    if url.starts_with('/') {
        url = format!("{instance}{url}");
    }
    if url.is_empty() {
        url = format!("{instance}/now/nav/ui/home");
    }

    let truthy = |s: &str| matches!(s.to_ascii_lowercase().as_str(), "true" | "1" | "yes" | "read" | "seen");
    let unread = ["read", "is_read", "seen", "viewed"]
        .iter()
        .find_map(|k| val.get(*k).filter(|s| !s.is_empty()))
        .map(|s| !truthy(s))
        .or_else(|| {
            ["status", "state"]
                .iter()
                .find_map(|k| val.get(*k).filter(|s| !s.is_empty()))
                .map(|s| matches!(s.to_ascii_lowercase().as_str(), "unread" | "new" | "0"))
        });

    Notice { id: val.get("sys_id").cloned().unwrap_or_default(), title, body, url, unread }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn interprets_display_value_all() {
        let rec = json!({
            "sys_id": {"value": "abc", "display_value": "abc"},
            "read": {"value": "false", "display_value": "false"},
            "payload": {"value": "{\"title\":\"INC0012 assigned to you\",\"body\":\"<b>Printer</b> broken\",\"route\":\"/now/nav/ui/classic/params/target/incident.do\"}", "display_value": ""}
        });
        let n = interpret(&rec, "https://x.service-now.com");
        assert_eq!(n.id, "abc");
        assert_eq!(n.title, "INC0012 assigned to you");
        assert_eq!(n.body, "Printer broken");
        assert_eq!(n.url, "https://x.service-now.com/now/nav/ui/classic/params/target/incident.do");
        assert_eq!(n.unread, Some(true));
    }

    /// Layout of ui_notification_inbox as returned by a real instance.
    #[test]
    fn next_experience_inbox_record() {
        let rec = json!({
            "sys_id": {"value": "b15c", "display_value": "b15c"},
            "trigger": {"value": "5439", "display_value": "SC Task assigned"},
            "target": {"value": "11111111111111111111111111111111", "display_value": "Catalog Task: SCTASK0000001"},
            "target_table": {"value": "sc_task", "display_value": "sc_task"},
            "route": {"value": "33333333333333333333333333333333", "display_value": "Next Experience Route"},
            "payload": {"value": "{\n  \"message_heading\" : \"Info: New SC Task\",\n  \"message\" : \"SCTASK0000001 has been assigned to your group.\",\n  \"actions\" : [ ]\n}", "display_value": "x"},
            "status": {"value": "new", "display_value": "New"}
        });
        let n = interpret(&rec, "https://x");
        assert_eq!(n.title, "Info: New SC Task");
        assert_eq!(n.body, "SCTASK0000001 has been assigned to your group.");
        assert_eq!(n.url, "https://x/sc_task.do?sys_id=11111111111111111111111111111111");
        assert_eq!(n.unread, Some(true));
        let read = json!({"sys_id": "1", "status": "read"});
        assert_eq!(interpret(&read, "https://x").unread, Some(false));
    }

    #[test]
    fn finds_g_ck() {
        let t = "0c4b4741abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789";
        assert_eq!(parse_g_ck(&format!("var x; window.g_ck = '{t}';")), Some(t.to_string()));
        assert_eq!(parse_g_ck(&format!("{{\"g_ck\": \"{t}\"}}")), Some(t.to_string()));
        assert_eq!(parse_g_ck("if (g_ck) {} var g_ck = '';"), None);
    }

    #[test]
    fn sidebar_chat_record() {
        let rec = json!({
            "sys_id": {"value": "a88b", "display_value": "a88b"},
            "title": {"value": "Server down", "display_value": "Server down"},
            "document": {"value": "22222222222222222222222222222222", "display_value": "Incident: INC0000001"},
            "table": {"value": "incident", "display_value": "incident"},
            "sys_updated_by": {"value": "jane.doe@example.com", "display_value": "jane.doe@example.com"},
            "sys_updated_on": {"value": "2026-11-25 09:34:26", "display_value": "2026-11-25 10:34:26"},
            "sys_mod_count": {"value": "6", "display_value": "6"},
            "last_sent_message": {"value": "2cbb", "display_value": "{\"type\":\"System\",\"message\":\"A added B.\"}"}
        });
        let c = Chat::from_record(&rec, "https://x");
        assert_eq!(c.author, "Jane Doe");
        assert_eq!(c.message, "A added B.");
        assert_eq!(c.url, "https://x/incident.do?sys_id=22222222222222222222222222222222");
        assert_eq!(c.updated, "2026-11-25 09:34:26#6");
        let card = json!({"sys_id": "1", "last_sent_message": r#"{"uiType":"OutputCard","uiMetadata":{"data":"{\"title\":\"Change Request\",\"subtitle\":\"CHG0000001\",\"description\":\"Patch\"}"}}"#});
        assert_eq!(Chat::from_record(&card, "https://x").message, "[Change Request - CHG0000001 - Patch]");
    }

    #[test]
    fn falls_back_to_record_link() {
        let rec = json!({
            "sys_id": "1",
            "title": "Approval requested",
            "table": "sysapproval_approver",
            "document": "0123456789abcdef0123456789abcdef"
        });
        let n = interpret(&rec, "https://x");
        assert_eq!(n.url, "https://x/sysapproval_approver.do?sys_id=0123456789abcdef0123456789abcdef");
        assert_eq!(n.unread, None);
        assert_eq!(n.body, "");
    }
}

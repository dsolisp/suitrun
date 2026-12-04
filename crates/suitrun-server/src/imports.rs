use serde::Deserialize;
use serde_json::json;

use crate::error::{AppError, AppResult};

#[derive(Debug, Clone)]
pub struct ImportedCase {
    pub external_key: Option<String>,
    pub title: String,
    pub summary: String,
    pub preconditions: String,
    pub steps: Vec<(String, String)>,
    pub folder_path: Vec<String>,
}

/// Minimal TestLink XML parser: walks `<testcase>` nodes and pulls name/summary/steps.
pub fn parse_testlink_xml(xml: &str) -> AppResult<Vec<ImportedCase>> {
    use quick_xml::events::Event;
    use quick_xml::Reader;

    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut cases = Vec::new();
    let mut buf = Vec::new();
    let mut current: Option<ImportedCase> = None;
    let mut in_summary = false;
    let mut in_preconditions = false;
    let mut in_steps = false;
    let mut step_action = String::new();
    let mut step_expected = String::new();
    let mut in_step_action = false;
    let mut in_step_expected = false;
    let mut folder_stack: Vec<String> = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).to_string();
                match name.as_str() {
                    "testsuite" | "folder" => {
                        let mut suite_name = String::new();
                        for attr in e.attributes().flatten() {
                            if attr.key.as_ref() == b"name" {
                                suite_name = String::from_utf8_lossy(&attr.value).to_string();
                            }
                        }
                        if !suite_name.is_empty() {
                            folder_stack.push(suite_name);
                        }
                    }
                    "testcase" => {
                        let mut title = String::new();
                        let mut external_key = None;
                        for attr in e.attributes().flatten() {
                            match attr.key.as_ref() {
                                b"name" => title = String::from_utf8_lossy(&attr.value).to_string(),
                                b"externalid" | b"id" => {
                                    external_key =
                                        Some(String::from_utf8_lossy(&attr.value).to_string());
                                }
                                _ => {}
                            }
                        }
                        current = Some(ImportedCase {
                            external_key,
                            title,
                            summary: String::new(),
                            preconditions: String::new(),
                            steps: Vec::new(),
                            folder_path: folder_stack.clone(),
                        });
                    }
                    "summary" => in_summary = true,
                    "preconditions" => in_preconditions = true,
                    "steps" => in_steps = true,
                    "actions" | "step_action" => {
                        if in_steps {
                            in_step_action = true;
                            step_action.clear();
                        }
                    }
                    "expectedresults" | "step_result" => {
                        if in_steps {
                            in_step_expected = true;
                            step_expected.clear();
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Text(t)) => {
                let text = t.unescape().unwrap_or_default().to_string();
                if let Some(ref mut c) = current {
                    if in_summary {
                        c.summary.push_str(&text);
                    } else if in_preconditions {
                        c.preconditions.push_str(&text);
                    } else if in_step_action {
                        step_action.push_str(&text);
                    } else if in_step_expected {
                        step_expected.push_str(&text);
                    }
                }
            }
            Ok(Event::End(e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).to_string();
                match name.as_str() {
                    "testsuite" | "folder" => {
                        folder_stack.pop();
                    }
                    "testcase" => {
                        if let Some(c) = current.take() {
                            cases.push(c);
                        }
                    }
                    "summary" => in_summary = false,
                    "preconditions" => in_preconditions = false,
                    "steps" => in_steps = false,
                    "step" | "step_details" => {
                        if let Some(ref mut c) = current {
                            if !step_action.is_empty() || !step_expected.is_empty() {
                                c.steps.push((step_action.clone(), step_expected.clone()));
                            }
                        }
                        step_action.clear();
                        step_expected.clear();
                    }
                    "actions" | "step_action" => in_step_action = false,
                    "expectedresults" | "step_result" => in_step_expected = false,
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => {
                return Err(AppError::BadRequest(format!("invalid TestLink XML: {e}")));
            }
            _ => {}
        }
        buf.clear();
    }

    Ok(cases)
}

#[derive(Debug, Deserialize)]
struct TestRailCsvRow {
    #[serde(alias = "ID", alias = "id", alias = "Case ID")]
    id: Option<String>,
    #[serde(alias = "Title", alias = "title", alias = "Case")]
    title: Option<String>,
    #[serde(alias = "Section", alias = "section", alias = "Folder", default)]
    section: Option<String>,
    #[serde(alias = "Preconditions", alias = "preconditions", default)]
    preconditions: Option<String>,
    #[serde(alias = "Steps", alias = "steps", default)]
    steps: Option<String>,
    #[serde(alias = "Expected Result", alias = "expected", default)]
    expected: Option<String>,
    #[serde(alias = "Priority", default)]
    #[allow(dead_code)]
    priority: Option<String>,
}

/// Parse a TestRail CSV export into imported cases.
pub fn parse_testrail_csv(csv_data: &str) -> AppResult<Vec<ImportedCase>> {
    let mut reader = csv::ReaderBuilder::new()
        .flexible(true)
        .trim(csv::Trim::All)
        .from_reader(csv_data.as_bytes());

    let mut cases = Vec::new();
    for (idx, result) in reader.deserialize::<TestRailCsvRow>().enumerate() {
        let row = result.map_err(|e| AppError::BadRequest(format!("CSV row {idx}: {e}")))?;
        let title = row
            .title
            .filter(|t| !t.is_empty())
            .ok_or_else(|| AppError::BadRequest(format!("CSV row {idx}: missing title")))?;

        let mut steps = Vec::new();
        if let Some(action) = row.steps.filter(|s| !s.is_empty()) {
            steps.push((
                action,
                row.expected.unwrap_or_default(),
            ));
        }

        let folder_path = row
            .section
            .filter(|s| !s.is_empty())
            .map(|s| s.split('/').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect())
            .unwrap_or_default();

        cases.push(ImportedCase {
            external_key: row.id,
            title,
            summary: String::new(),
            preconditions: row.preconditions.unwrap_or_default(),
            steps,
            folder_path,
        });
    }

    Ok(cases)
}

pub fn imported_case_to_json(c: &ImportedCase) -> serde_json::Value {
    json!({
        "external_key": c.external_key,
        "title": c.title,
        "summary": c.summary,
        "preconditions": c.preconditions,
        "folder_path": c.folder_path,
        "steps": c.steps.iter().map(|(a, e)| json!({"action": a, "expected": e})).collect::<Vec<_>>(),
    })
}

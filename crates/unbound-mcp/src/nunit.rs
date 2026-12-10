use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestCaseResult {
    pub name: String,
    pub fullname: String,
    pub classname: String,
    pub methodname: String,
    pub result: String,
    pub duration: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stack_trace: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestRunReport {
    pub total: usize,
    pub passed: usize,
    pub failed: usize,
    pub skipped: usize,
    pub inconclusive: usize,
    pub duration: f64,
    pub result: String,
    pub test_cases: Vec<TestCaseResult>,
}

/// Parses an NUnit 3 XML test report produced by `unbound test` / Unity Test Framework.
pub fn parse_nunit_xml(xml: &str) -> Result<TestRunReport> {
    let input = xml.trim_start_matches('\u{feff}');
    let mut parser = XmlScanner::new(input);

    let mut report: Option<TestRunReport> = None;
    let mut current_case: Option<TestCaseResult> = None;
    let mut case_stack: Vec<String> = Vec::new();
    let mut text_capture: Option<TextTarget> = None;
    let mut text_buf = String::new();

    while let Some(token) = parser.next_token()? {
        match token {
            Token::StartTag {
                name,
                attrs,
                self_closing,
            } => {
                if name == "test-run" && report.is_none() {
                    let parsed = TestRunReport {
                        total: parse_usize_attr(&attrs, "total")?,
                        passed: parse_usize_attr(&attrs, "passed")?,
                        failed: parse_usize_attr(&attrs, "failed")?,
                        skipped: parse_usize_attr(&attrs, "skipped")?,
                        inconclusive: parse_usize_attr(&attrs, "inconclusive")?,
                        duration: parse_f64_attr(&attrs, "duration")?,
                        result: attr_value(&attrs, "result").unwrap_or_default(),
                        test_cases: Vec::new(),
                    };
                    report = Some(parsed);
                } else if name == "test-case" {
                    let case = TestCaseResult {
                        name: attr_value(&attrs, "name").unwrap_or_default(),
                        fullname: attr_value(&attrs, "fullname").unwrap_or_default(),
                        classname: attr_value(&attrs, "classname").unwrap_or_default(),
                        methodname: attr_value(&attrs, "methodname").unwrap_or_default(),
                        result: attr_value(&attrs, "result").unwrap_or_default(),
                        duration: parse_f64_attr(&attrs, "duration")?,
                        failure_message: None,
                        stack_trace: None,
                        reason: None,
                        output: None,
                    };
                    if self_closing {
                        if let Some(rep) = report.as_mut() {
                            rep.test_cases.push(case);
                        }
                    } else {
                        current_case = Some(case);
                        case_stack.clear();
                        text_capture = None;
                        text_buf.clear();
                    }
                } else if current_case.is_some() && !self_closing {
                    let parent = case_stack.last().map(String::as_str);
                    text_capture = match (parent, name.as_str()) {
                        (Some("failure"), "message") => Some(TextTarget::FailureMessage),
                        (Some("failure"), "stack-trace") => Some(TextTarget::StackTrace),
                        (Some("reason"), "message") => Some(TextTarget::Reason),
                        (None, "output") => Some(TextTarget::Output),
                        _ => None,
                    };
                    if text_capture.is_some() {
                        text_buf.clear();
                    }
                    case_stack.push(name);
                }
            }
            Token::EndTag { name } => {
                if current_case.is_some() {
                    if name == "test-case" && case_stack.is_empty() {
                        if let (Some(rep), Some(case)) = (report.as_mut(), current_case.take()) {
                            rep.test_cases.push(case);
                        }
                        text_capture = None;
                        text_buf.clear();
                    } else if let Some(top) = case_stack.last()
                        && top == &name
                    {
                        if let (Some(target), Some(case)) =
                            (text_capture.take(), current_case.as_mut())
                        {
                            let captured = std::mem::take(&mut text_buf);
                            match target {
                                TextTarget::FailureMessage => case.failure_message = Some(captured),
                                TextTarget::StackTrace => case.stack_trace = Some(captured),
                                TextTarget::Reason => case.reason = Some(captured),
                                TextTarget::Output => case.output = Some(captured),
                            }
                        }
                        case_stack.pop();
                    }
                }
            }
            Token::Text(text) => {
                if text_capture.is_some() {
                    text_buf.push_str(&text);
                }
            }
        }
    }

    report.context("missing <test-run> root element in NUnit XML")
}

#[derive(Clone, Copy)]
enum TextTarget {
    FailureMessage,
    StackTrace,
    Reason,
    Output,
}

enum Token {
    StartTag {
        name: String,
        attrs: Vec<(String, String)>,
        self_closing: bool,
    },
    EndTag {
        name: String,
    },
    Text(String),
}

struct XmlScanner<'a> {
    input: &'a str,
    pos: usize,
}

impl<'a> XmlScanner<'a> {
    fn new(input: &'a str) -> Self {
        Self { input, pos: 0 }
    }

    fn rest(&self) -> &'a str {
        &self.input[self.pos..]
    }

    fn next_token(&mut self) -> Result<Option<Token>> {
        loop {
            if self.pos >= self.input.len() {
                return Ok(None);
            }

            let rest = self.rest();
            if let Some(after_cdata) = rest.strip_prefix("<![CDATA[") {
                let Some(end_idx) = after_cdata.find("]]>") else {
                    bail!("unterminated CDATA section at byte {}", self.pos);
                };
                let content = after_cdata[..end_idx].to_string();
                self.pos += "<![CDATA[".len() + end_idx + "]]>".len();
                return Ok(Some(Token::Text(content)));
            }

            if let Some(after_comment) = rest.strip_prefix("<!--") {
                let Some(end_idx) = after_comment.find("-->") else {
                    bail!("unterminated XML comment at byte {}", self.pos);
                };
                self.pos += "<!--".len() + end_idx + "-->".len();
                continue;
            }

            if let Some(after_pi) = rest.strip_prefix("<?") {
                let Some(end_idx) = after_pi.find("?>") else {
                    bail!(
                        "unterminated XML processing instruction at byte {}",
                        self.pos
                    );
                };
                self.pos += "<?".len() + end_idx + "?>".len();
                continue;
            }

            if rest.starts_with("<!") {
                let Some(end_idx) = rest.find('>') else {
                    bail!("unterminated XML declaration at byte {}", self.pos);
                };
                self.pos += end_idx + 1;
                continue;
            }

            if let Some(after_close) = rest.strip_prefix("</") {
                let Some(end_idx) = after_close.find('>') else {
                    bail!("unterminated closing tag at byte {}", self.pos);
                };
                let name = after_close[..end_idx].trim().to_string();
                self.pos += "</".len() + end_idx + 1;
                return Ok(Some(Token::EndTag { name }));
            }

            if rest.starts_with('<') {
                return Ok(Some(self.parse_start_tag()?));
            }

            let next_lt = rest.find('<').unwrap_or(rest.len());
            let raw_text = &rest[..next_lt];
            self.pos += next_lt;
            return Ok(Some(Token::Text(unescape_xml(raw_text))));
        }
    }

    fn parse_start_tag(&mut self) -> Result<Token> {
        debug_assert!(self.rest().starts_with('<'));
        let tag_start = self.pos;
        self.pos += 1; // skip '<'

        self.skip_ws();
        let name = self.read_name();
        if name.is_empty() {
            bail!("empty XML tag name at byte {tag_start}");
        }

        let mut attrs = Vec::new();
        let mut self_closing = false;

        loop {
            self.skip_ws();
            let rest = self.rest();
            if rest.is_empty() {
                bail!("unterminated start tag <{name}> at byte {tag_start}");
            }
            if rest.starts_with("/>") {
                self.pos += 2;
                self_closing = true;
                break;
            }
            if rest.starts_with('>') {
                self.pos += 1;
                break;
            }

            let attr_name = self.read_name();
            if attr_name.is_empty() {
                bail!("unexpected character in tag <{name}> at byte {}", self.pos);
            }
            self.skip_ws();
            if !self.rest().starts_with('=') {
                bail!("expected '=' after attribute '{attr_name}' in <{name}>");
            }
            self.pos += 1;
            self.skip_ws();

            let quote = self
                .rest()
                .chars()
                .next()
                .filter(|&c| c == '"' || c == '\'')
                .with_context(|| format!("expected quoted value for attribute '{attr_name}'"))?;
            self.pos += 1;

            let Some(val_end) = self.rest().find(quote) else {
                bail!("unterminated attribute value for '{attr_name}' in <{name}>");
            };
            let raw_val = &self.rest()[..val_end];
            self.pos += val_end + 1;
            attrs.push((attr_name, unescape_xml(raw_val)));
        }

        Ok(Token::StartTag {
            name,
            attrs,
            self_closing,
        })
    }

    fn skip_ws(&mut self) {
        let len = self
            .rest()
            .bytes()
            .take_while(|b| b.is_ascii_whitespace())
            .count();
        self.pos += len;
    }

    fn read_name(&mut self) -> String {
        let len = self
            .rest()
            .bytes()
            .take_while(|b| {
                !b.is_ascii_whitespace() && !matches!(*b, b'=' | b'>' | b'/' | b'<' | b'"' | b'\'')
            })
            .count();
        let name = self.rest()[..len].to_string();
        self.pos += len;
        name
    }
}

fn attr_value(attrs: &[(String, String)], key: &str) -> Option<String> {
    attrs.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
}

fn parse_usize_attr(attrs: &[(String, String)], key: &str) -> Result<usize> {
    match attr_value(attrs, key) {
        Some(v) if !v.is_empty() => v
            .parse::<usize>()
            .with_context(|| format!("invalid integer attribute {key}='{v}'")),
        _ => Ok(0),
    }
}

fn parse_f64_attr(attrs: &[(String, String)], key: &str) -> Result<f64> {
    match attr_value(attrs, key) {
        Some(v) if !v.is_empty() => v
            .parse::<f64>()
            .with_context(|| format!("invalid float attribute {key}='{v}'")),
        _ => Ok(0.0),
    }
}

fn unescape_xml(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    let bytes = s.as_bytes();
    while i < bytes.len() {
        if bytes[i] == b'&'
            && let Some(semi_rel) = s[i..].find(';')
        {
            let entity = &s[i + 1..i + semi_rel];
            let decoded = match entity {
                "lt" => Some('<'),
                "gt" => Some('>'),
                "amp" => Some('&'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                    u32::from_str_radix(&entity[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                }
                _ if entity.starts_with('#') => {
                    entity[1..].parse::<u32>().ok().and_then(char::from_u32)
                }
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
                i += semi_rel + 1;
                continue;
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nunit3_xml_with_cdata_entities_and_nested_suites() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<!-- sample report -->
<test-run id="2" testcasecount="3" result="Failed" total="3" passed="1" failed="1" inconclusive="0" skipped="1" duration="1.25">
  <test-suite type="Assembly" name="Tests.dll" result="Failed">
    <test-suite type="TestFixture" name="MathTests" result="Failed">
      <test-case name="AddsNumbers" fullname="MathTests.AddsNumbers" classname="MathTests" methodname="AddsNumbers" result="Passed" duration="0.012" />
      <test-case name="FailsWithDetails" fullname="MathTests.FailsWithDetails" classname="MathTests" methodname="FailsWithDetails" result="Failed" duration="0.45">
        <failure>
          <message><![CDATA[Expected: <42> & "ok"
  But was: <0>]]></message>
          <stack-trace><![CDATA[at MathTests.FailsWithDetails() in Assets/Tests/MathTests.cs:line 19]]></stack-trace>
        </failure>
        <output>Log line 1 &amp; &lt;tag&gt;&#10;Log line 2</output>
      </test-case>
      <test-case name="SkippedCase" fullname="MathTests.SkippedCase" classname="MathTests" methodname="SkippedCase" result="Skipped" duration="0.0">
        <reason>
          <message>Not ready &apos;yet&apos;</message>
        </reason>
      </test-case>
    </test-suite>
  </test-suite>
</test-run>"#;

        let report = parse_nunit_xml(xml).unwrap();
        assert_eq!(report.total, 3);
        assert_eq!(report.passed, 1);
        assert_eq!(report.failed, 1);
        assert_eq!(report.skipped, 1);
        assert_eq!(report.inconclusive, 0);
        assert_eq!(report.result, "Failed");
        assert!((report.duration - 1.25).abs() < 1e-6);
        assert_eq!(report.test_cases.len(), 3);

        assert_eq!(report.test_cases[0].name, "AddsNumbers");
        assert_eq!(report.test_cases[0].result, "Passed");
        assert!(report.test_cases[0].failure_message.is_none());

        let failed = &report.test_cases[1];
        assert_eq!(
            failed.failure_message.as_deref(),
            Some("Expected: <42> & \"ok\"\n  But was: <0>")
        );
        assert_eq!(
            failed.stack_trace.as_deref(),
            Some("at MathTests.FailsWithDetails() in Assets/Tests/MathTests.cs:line 19")
        );
        assert_eq!(
            failed.output.as_deref(),
            Some("Log line 1 & <tag>\nLog line 2")
        );

        let skipped = &report.test_cases[2];
        assert_eq!(skipped.reason.as_deref(), Some("Not ready 'yet'"));
    }

    #[test]
    fn rejects_xml_without_test_run() {
        assert!(parse_nunit_xml("<other/>").is_err());
    }
}

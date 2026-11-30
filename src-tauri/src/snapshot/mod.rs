//! Read-only A650M snapshot model.
pub mod acquisition;
pub mod comparison;
use crate::catalog::{load_embedded_parameters, ParameterRecord, PARAMETERS_CSV};
use crate::safety::persistent_setting;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

const MAX_BYTES: usize = 2 * 1024 * 1024;
const RATINGS: [&str; 3] = ["F00.20", "F00.21", "F00.22"];
const SENSITIVE: [&str; 3] = ["F00.00", "F00.19", "F00.24"];

#[derive(Debug, thiserror::Error)]
#[error("Invalid snapshot: {0}")]
pub struct SnapshotError(String);
type Result<T> = std::result::Result<T, SnapshotError>;
fn invalid(message: impl Into<String>) -> SnapshotError { SnapshotError(message.into()) }

fn catalog_hash() -> String { format!("{:x}", Sha256::digest(PARAMETERS_CSV.as_bytes())) }
fn catalog() -> Result<BTreeMap<String, ParameterRecord>> {
    let rows = load_embedded_parameters();
    let map: BTreeMap<_, _> = rows.into_iter().map(|p| (p.param_id.clone(), p)).collect();
    if map.len() != 617 { return Err(invalid("catalog must contain 617 unique rows")); }
    Ok(map)
}
fn address(p: &ParameterRecord) -> Result<u16> {
    u16::from_str_radix(p.modbus_address.trim_start_matches("0x"), 16)
        .map_err(|_| invalid(format!("address {}", p.param_id)))
}
fn decode(p: &ParameterRecord, raw: u16) -> Result<(i32, f64)> {
    let n = match p.data_type.as_str() {
        "int16" => i32::from(raw as i16),
        "uint16" | "enum16" => i32::from(raw),
        _ => return Err(invalid(format!("type {}", p.param_id))),
    };
    let scale = p.scale.parse::<f64>().map_err(|_| invalid("scale"))?;
    if !scale.is_finite() || scale <= 0.0 { return Err(invalid("scale")); }
    Ok((n, f64::from(n) * scale))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin { Physical, Simulator }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Transport { SerialRtu, RtuOverTcp, ModbusTcp, Simulator }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Connection {
    pub origin: Origin,
    pub transport: Transport,
    pub endpoint: String,
    pub unit_id: u8,
    pub session_id: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Completion { Completed, Cancelled, LinkLost, SessionChanged }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadFailure { Timeout, ModbusException, TransportError, InvalidResponse }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "quality", rename_all = "snake_case", deny_unknown_fields)]
pub enum Reading {
    Ok { raw: u16, decoded: i32, value: f64, received_at: DateTime<Utc>, rtt_ms: u64 },
    Failed { failure: ReadFailure, exception: Option<u8>, detail: String, at: DateTime<Utc> },
    RawOnly { raw: u16, received_at: DateTime<Utc>, rtt_ms: u64 },
    NotSelected,
    NotRead,
    Cancelled,
    ExcludedSensitive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferClass { ReadOnly, Restricted, ReviewRequired }
fn classify(p: &ParameterRecord) -> TransferClass {
    if p.access != "RW" { TransferClass::ReadOnly }
    else if !persistent_setting(p) { TransferClass::Restricted }
    else { TransferClass::ReviewRequired }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    code: String,
    address: u16,
    data_type: String,
    scale: String,
    unit: String,
    reading: Reading,
}
impl Row {
    pub fn code(&self) -> &str { &self.code }
    pub fn reading(&self) -> &Reading { &self.reading }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    schema_version: String,
    snapshot_id: String,
    name: String,
    model: String,
    catalog_revision: String,
    catalog_sha256: String,
    firmware: Option<String>,
    app_version: String,
    connection: Connection,
    started_at: DateTime<Utc>,
    ended_at: DateTime<Utc>,
    completion: Completion,
    groups: BTreeSet<String>,
    parameters: Vec<Row>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RatingMatch { Equal, Different, Unknown }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct RatingComparison {
    pub power: RatingMatch,
    pub voltage: RatingMatch,
    pub current: RatingMatch,
    pub physical_sources: bool,
}
impl RatingComparison {
    /// Even a match is not permission to write or proof of full compatibility.
    pub fn requires_warning(&self) -> bool {
        !self.physical_sources || [self.power, self.voltage, self.current]
            .iter().any(|v| *v != RatingMatch::Equal)
    }
}

fn planned(p: &ParameterRecord, groups: &BTreeSet<String>) -> bool {
    groups.contains(&p.group) || RATINGS.contains(&p.param_id.as_str())
        || (groups.contains("U00") && p.param_id == "F15.08")
}
fn initial(p: &ParameterRecord, groups: &BTreeSet<String>) -> Reading {
    if SENSITIVE.contains(&p.param_id.as_str()) { Reading::ExcludedSensitive }
    else if planned(p, groups) { Reading::NotRead }
    else { Reading::NotSelected }
}

impl Snapshot {
    /// F15.08: 0 = signed, 1 = absolute. Unknown must not imply signed.
    fn frequency_mode(&self) -> Option<u16> {
        self.parameters.iter().find(|r| r.code == "F15.08").and_then(|r| match &r.reading {
            Reading::Ok { raw: 0, .. } => Some(0),
            Reading::Ok { raw: 1, .. } => Some(1),
            _ => None,
        })
    }
    pub fn rows(&self) -> &[Row] { &self.parameters }
    pub fn completion(&self) -> Completion { self.completion }
    pub fn transfer_class(&self, code: &str) -> Result<TransferClass> {
        let c = catalog()?;
        c.get(code).map(classify).ok_or_else(|| invalid("unknown parameter"))
    }
    pub fn to_json(&self) -> Result<String> {
        self.validate()?;
        let text = serde_json::to_string_pretty(self).map_err(|e| invalid(e.to_string()))?;
        if text.len() > MAX_BYTES { return Err(invalid("file exceeds 2 MiB")); }
        Ok(text)
    }
    pub fn from_json(text: &str) -> Result<Self> {
        if text.len() > MAX_BYTES { return Err(invalid("file exceeds 2 MiB")); }
        let result: Self = serde_json::from_str(text.strip_prefix('\u{feff}').unwrap_or(text))
            .map_err(|e| invalid(e.to_string()))?;
        result.validate()?;
        Ok(result)
    }
    pub fn compare_ratings(&self, other: &Self) -> Result<RatingComparison> {
        self.validate()?;
        other.validate()?;
        let c = catalog()?;
        let compare = |code: &str| -> RatingMatch {
            let get = |s: &Self| -> Option<u16> {
                let p = c.get(code)?;
                let row = s.parameters.iter().find(|r| r.code == code)?;
                if let Reading::Ok { raw, value, .. } = &row.reading {
                    let min = p.min_value.parse::<f64>().ok()?;
                    let max = p.max_value.parse::<f64>().ok()?;
                    if *value >= min - 1e-9 && *value <= max + 1e-9 { return Some(*raw); }
                }
                None
            };
            match (get(self), get(other)) {
                (Some(a), Some(b)) if a == b => RatingMatch::Equal,
                (Some(_), Some(_)) => RatingMatch::Different,
                _ => RatingMatch::Unknown,
            }
        };
        Ok(RatingComparison { power: compare(RATINGS[0]), voltage: compare(RATINGS[1]),
            current: compare(RATINGS[2]), physical_sources: self.connection.origin == Origin::Physical
                && other.connection.origin == Origin::Physical })
    }
    fn validate(&self) -> Result<()> {
        if self.schema_version != "1.0" || self.model != "A650M" || self.catalog_revision != "3"
            || self.catalog_sha256 != catalog_hash() || self.snapshot_id.trim().is_empty()
            || self.name.trim().is_empty() || self.name.len()>256 || self.snapshot_id.len()>128
            || self.firmware.as_ref().is_some_and(|s|s.len()>128) || self.app_version.trim().is_empty() || self.app_version.len()>128
            || self.connection.endpoint.len()>1024
            || self.started_at > self.ended_at || self.connection.endpoint.trim().is_empty()
            || !(1..=247).contains(&self.connection.unit_id)
            || self.connection.session_id == 0
            || ((self.connection.origin == Origin::Simulator) != (self.connection.transport == Transport::Simulator)) {
            return Err(invalid("header, catalog or connection"));
        }
        let c = catalog()?;
        if self.groups.is_empty() || self.groups.iter().any(|g| !c.values().any(|p| &p.group == g))
            || self.parameters.len() != c.len() { return Err(invalid("groups or row count")); }
        let mut seen = BTreeSet::new();
        for row in &self.parameters {
            let p = c.get(&row.code).ok_or_else(|| invalid("unknown parameter"))?;
            if !seen.insert(&row.code) || row.address != address(p)?
                || row.data_type != p.data_type || row.scale != p.scale || row.unit != p.unit {
                return Err(invalid(format!("metadata or duplicate {}", row.code)));
            }
            match initial(p, &self.groups) {
                Reading::ExcludedSensitive if row.reading != Reading::ExcludedSensitive => return Err(invalid("sensitive parameter")),
                Reading::NotSelected if row.reading != Reading::NotSelected => return Err(invalid("unselected parameter")),
                Reading::NotRead => match &row.reading {
                    Reading::Ok { raw, decoded, value, received_at, .. } => {
                        let (n, v) = if row.code == "U00.00" {
                            match self.frequency_mode() {
                                Some(0) => decode(p, *raw)?,
                                Some(1) => (i32::from(*raw), f64::from(*raw) / 100.0),
                                _ => return Err(invalid("frequency mode unknown")),
                            }
                        } else { decode(p, *raw)? };
                        if n != *decoded || !value.is_finite() || (*value-v).abs() > 1e-9
                            || *received_at < self.started_at || *received_at > self.ended_at {
                            return Err(invalid(format!("reading {}", row.code)));
                        }
                    }
                    Reading::RawOnly { received_at, .. } if row.code == "U00.00" && self.frequency_mode().is_none()
                        && *received_at >= self.started_at && *received_at <= self.ended_at => {},
                    Reading::Failed { failure, exception, at, .. } => {
                        if (*failure == ReadFailure::ModbusException) != exception.is_some()
                            || exception == &Some(0) || *at < self.started_at || *at > self.ended_at {
                            return Err(invalid("failure metadata"));
                        }
                    }
                    Reading::NotRead if matches!(self.completion, Completion::LinkLost | Completion::SessionChanged) => {},
                    Reading::Cancelled if self.completion == Completion::Cancelled => {},
                    _ => return Err(invalid("inconsistent completion")),
                },
                _ => {},
            }
        }
        Ok(())
    }
}

pub struct SnapshotBuilder {
    snapshot: Snapshot,
    catalog: BTreeMap<String, ParameterRecord>,
}
impl SnapshotBuilder {
    pub fn new(id: String, name: String, firmware: Option<String>, connection: Connection,
        groups: BTreeSet<String>, started_at: DateTime<Utc>) -> Result<Self> {
        let c = catalog()?;
        let parameters = c.values().map(|p| Ok(Row { code: p.param_id.clone(),
            address: address(p)?, data_type: p.data_type.clone(), scale: p.scale.clone(),
            unit: p.unit.clone(), reading: initial(p, &groups) })).collect::<Result<Vec<_>>>()?;
        let snapshot = Snapshot { schema_version: "1.0".into(), snapshot_id: id, name,
            model: "A650M".into(), catalog_revision: "3".into(), catalog_sha256: catalog_hash(),
            firmware, app_version: env!("CARGO_PKG_VERSION").into(), connection, started_at,
            ended_at: started_at, completion: Completion::LinkLost, groups, parameters };
        snapshot.validate()?;
        Ok(Self { snapshot, catalog: c })
    }
    /// Pending targets are explicit and include the nameplate even for partial group reads.
    pub fn targets(&self) -> impl Iterator<Item = (&str, u16)> {
        self.snapshot.parameters.iter().filter(|r| r.reading == Reading::NotRead)
            .map(|r| (r.code.as_str(), r.address))
    }
    fn pending(&mut self, session: u64, code: &str, at: DateTime<Utc>) -> Result<&mut Row> {
        if session != self.snapshot.connection.session_id || at < self.snapshot.started_at {
            return Err(invalid("stale session or timestamp"));
        }
        let row = self.snapshot.parameters.iter_mut().find(|r| r.code == code)
            .ok_or_else(|| invalid("unknown parameter"))?;
        if row.reading != Reading::NotRead { return Err(invalid("not pending")); }
        Ok(row)
    }
    pub fn record_word(&mut self, session: u64, code: &str, raw: u16,
        at: DateTime<Utc>, rtt_ms: u64) -> Result<()> {
        let p = self.catalog.get(code).ok_or_else(|| invalid("unknown parameter"))?;
        let reading = if code == "U00.00" {
            match self.snapshot.frequency_mode() {
                Some(0) => { let (decoded, value) = decode(p, raw)?; Reading::Ok { raw, decoded, value, received_at: at, rtt_ms } },
                Some(1) => Reading::Ok { raw, decoded: i32::from(raw), value: f64::from(raw)/100.0, received_at: at, rtt_ms },
                _ => Reading::RawOnly { raw, received_at: at, rtt_ms },
            }
        } else { let (decoded, value) = decode(p, raw)?; Reading::Ok { raw, decoded, value, received_at: at, rtt_ms } };
        self.pending(session, code, at)?.reading = reading;
        Ok(())
    }
    pub fn record_failure(&mut self, session: u64, code: &str, failure: ReadFailure,
        exception: Option<u8>, detail: String, at: DateTime<Utc>) -> Result<()> {
        if (failure == ReadFailure::ModbusException) != exception.is_some() || exception == Some(0) {
            return Err(invalid("failure metadata"));
        }
        self.pending(session, code, at)?.reading = Reading::Failed { failure, exception, detail, at };
        Ok(())
    }
    pub fn finish(mut self, completion: Completion, ended_at: DateTime<Utc>) -> Result<Snapshot> {
        self.snapshot.completion = completion;
        self.snapshot.ended_at = ended_at;
        if completion == Completion::Cancelled {
            for row in &mut self.snapshot.parameters {
                if row.reading == Reading::NotRead { row.reading = Reading::Cancelled; }
            }
        }
        self.snapshot.validate()?;
        Ok(self.snapshot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn start(groups: &[&str], origin: Origin) -> SnapshotBuilder {
        SnapshotBuilder::new("id".into(), "snapshot".into(), None,
            Connection { origin, transport: if origin == Origin::Simulator { Transport::Simulator } else { Transport::ModbusTcp },
                endpoint: "test".into(), unit_id: 1, session_id: 1 },
            groups.iter().map(|s| s.to_string()).collect(), Utc::now()).unwrap()
    }
    fn partial(power: Option<u16>, origin: Origin) -> Snapshot {
        let mut b = start(&["F15"], origin);
        if let Some(raw) = power { b.record_word(1, "F00.20", raw, Utc::now(), 1).unwrap(); }
        b.record_word(1, "F00.21", 380, Utc::now(), 1).unwrap();
        b.record_word(1, "F00.22", 300, Utc::now(), 1).unwrap();
        b.finish(Completion::Cancelled, Utc::now()).unwrap()
    }
    #[test]
    fn full_and_partial_plans() {
        let groups: BTreeSet<_> = catalog().unwrap().values().map(|p| p.group.clone()).collect();
        let refs: Vec<_> = groups.iter().map(String::as_str).collect();
        let all = start(&refs, Origin::Physical);
        assert_eq!(all.targets().count(), 614);
        let b = start(&["F15"], Origin::Physical);
        for code in RATINGS { assert!(b.targets().any(|(c, _)| c == code)); }
        assert!(!b.targets().any(|(c, _)| c == "F00.00"));
        assert!(!b.targets().any(|(c, _)| c == "U00.00"));
    }
    #[test]
    fn zero_signed_failure_and_roundtrip() {
        let mut b = start(&["U00", "F15"], Origin::Physical);
        b.record_word(1, "F15.08", 0, Utc::now(), 1).unwrap();
        b.record_word(1, "U00.00", 0xEC78, Utc::now(), 2).unwrap();
        b.record_word(1, "F15.03", 0, Utc::now(), 3).unwrap();
        b.record_failure(1, "F15.04", ReadFailure::ModbusException, Some(2), "test".into(), Utc::now()).unwrap();
        b.record_failure(1, "F00.20", ReadFailure::Timeout, None, "timeout".into(), Utc::now()).unwrap();
        let s = b.finish(Completion::Cancelled, Utc::now()).unwrap();
        assert_eq!(s.rows().len(), 617);
        assert!(matches!(s.rows().iter().find(|r| r.code()=="U00.00").unwrap().reading(), Reading::Ok { decoded: -5000, .. }));
        assert!(matches!(s.rows().iter().find(|r| r.code()=="F15.03").unwrap().reading(), Reading::Ok { raw: 0, .. }));
        assert_eq!(s, Snapshot::from_json(&s.to_json().unwrap()).unwrap());
        assert!(Snapshot::from_json("{}").is_err());
        let mut v: serde_json::Value = serde_json::from_str(&s.to_json().unwrap()).unwrap();
        v["model"] = "A150".into();
        assert!(Snapshot::from_json(&v.to_string()).is_err());
        v["model"] = "A650M".into();
        v["parameters"][0]["address"] = 65535.into();
        assert!(Snapshot::from_json(&v.to_string()).is_err());
    }
    #[test]
    fn unknown_frequency_and_symmetric_size_limit() {
        let mut b=start(&["U00"],Origin::Physical);
        b.record_word(1,"U00.00",0xEC78,Utc::now(),1).unwrap();
        let snap=b.finish(Completion::Cancelled,Utc::now()).unwrap();
        assert!(matches!(snap.rows().iter().find(|r|r.code()=="U00.00").unwrap().reading(),Reading::RawOnly{raw:0xEC78,..}));
        assert!(Snapshot::from_json(&" ".repeat(MAX_BYTES+1)).is_err());
        let mut oversized=snap;oversized.name="x".repeat(MAX_BYTES);
        assert!(oversized.to_json().is_err());
    }
    #[test]
    fn stale_duplicate_and_unfinished_rejected() {
        let mut b = start(&["F15"], Origin::Physical);
        assert!(b.record_word(2, "F15.03", 0, Utc::now(), 1).is_err());
        assert!(b.record_word(1, "F00.00", 0, Utc::now(), 1).is_err());
        b.record_word(1, "F15.03", 0, Utc::now(), 1).unwrap();
        assert!(b.record_word(1, "F15.03", 1, Utc::now(), 1).is_err());
        assert!(b.finish(Completion::Completed, Utc::now()).is_err());
    }
    #[test]
    fn rating_warnings_and_transfer_classes() {
        let a = partial(Some(150), Origin::Physical);
        assert!(!a.compare_ratings(&partial(Some(150), Origin::Physical)).unwrap().requires_warning());
        let b = a.compare_ratings(&partial(Some(220), Origin::Physical)).unwrap();
        assert_eq!(b.power, RatingMatch::Different);
        assert!(b.requires_warning());
        assert_eq!(a.compare_ratings(&partial(None, Origin::Physical)).unwrap().power, RatingMatch::Unknown);
        assert_eq!(a.compare_ratings(&partial(Some(0), Origin::Physical)).unwrap().power, RatingMatch::Unknown);
        assert!(a.compare_ratings(&partial(Some(150), Origin::Simulator)).unwrap().requires_warning());
        assert_eq!(a.transfer_class("F00.20").unwrap(), TransferClass::ReadOnly);
        assert_eq!(a.transfer_class("U00.00").unwrap(), TransferClass::ReadOnly);
        assert_eq!(a.transfer_class("F08.30").unwrap(), TransferClass::Restricted);
        assert_eq!(a.transfer_class("F08.01").unwrap(), TransferClass::ReviewRequired);
    }
}

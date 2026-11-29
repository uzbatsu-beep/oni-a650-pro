//! Pure offline comparison. No actor, transport, or write API.
use super::{catalog, classify, decode, invalid, Completion, Origin, RatingMatch, Reading, Result, Snapshot, TransferClass, RATINGS, SENSITIVE};
use crate::{catalog::ParameterRecord, ods::parse_studio_profile};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Deserialize)]
#[serde(tag="kind", rename_all="snake_case", deny_unknown_fields)]
pub enum Input {
    Snapshot { content: String },
    Ods { content: String },
    Factory,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all="snake_case")]
pub enum Status { Equal, Changed, MissingA, MissingB, MissingBoth, Incompatible, NotApplicable }
impl Status {
    fn as_str(self) -> &'static str {
        match self { Self::Equal=>"equal", Self::Changed=>"changed", Self::MissingA=>"missing_a",
            Self::MissingB=>"missing_b", Self::MissingBoth=>"missing_both",
            Self::Incompatible=>"incompatible", Self::NotApplicable=>"not_applicable" }
    }
}
#[derive(Debug, Clone, Serialize)]
pub struct Value {
    pub raw: Option<u16>,
    pub decoded: Option<i32>,
    pub value: Option<f64>,
    pub label: Option<String>,
    pub quality: String,
}
impl Value {
    fn absent(quality: &str) -> Self { Self { raw:None, decoded:None, value:None, label:None, quality:quality.into() } }
    fn word(p:&ParameterRecord, raw:u16, decoded:i32, value:f64, quality:&str) -> Self {
        let label = if p.data_type=="enum16" {
            p.enum_values.split(';').filter_map(|s|s.split_once('='))
                .find(|(code,_)|code.trim().parse::<u16>().ok()==Some(raw))
                .map(|(_,label)|label.to_owned())
        } else { None };
        let quality = if p.data_type=="enum16" && label.is_none() { "unknown_enum" } else { quality };
        Self { raw:Some(raw), decoded:Some(decoded), value:Some(value), label, quality:quality.into() }
    }
    fn comparable(&self) -> bool { matches!(self.quality.as_str(),"ok"|"ods_set"|"factory") }
    fn incompatible(&self) -> bool { matches!(self.quality.as_str(),"raw_only"|"invalid"|"unknown_enum") }
    fn not_applicable(&self) -> bool { matches!(self.quality.as_str(),"not_applicable"|"excluded_sensitive") }
}
#[derive(Debug, Clone, Serialize)]
pub struct SourceInfo {
    pub kind: &'static str,
    pub name: String,
    pub snapshot_id: Option<String>,
    pub origin: Option<Origin>,
    pub completion: Option<Completion>,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
    pub firmware: Option<String>,
    pub ratings: [Option<f64>;3],
    pub frequency_mode: Option<u16>,
}
struct Source { info: SourceInfo, values: BTreeMap<String,Value> }
fn integer_word(p:&ParameterRecord,n:i32)->Option<u16> {
    match p.data_type.as_str() {
        "int16" if (-32768..=32767).contains(&n) => Some(n as i16 as u16),
        "uint16"|"enum16" if (0..=65535).contains(&n) => Some(n as u16),
        _=>None,
    }
}
fn default_word(p:&ParameterRecord)->Option<u16> {
    let value=p.default_value.trim().replace(',',".").parse::<f64>().ok()?;
    let scale=p.scale.parse::<f64>().ok()?;
    if !value.is_finite() || !scale.is_finite() || scale<=0.0 {return None;}
    // An explicitly contradictory numeric default is not a reference value.
    for (bound, lower) in [(&p.min_value,true),(&p.max_value,false)] {
        if let Ok(n)=bound.parse::<f64>() {
            if (lower && value<n-1e-9)||(!lower && value>n+1e-9) {return None;}
        }
    }
    let n=value/scale;
    if !n.is_finite() || (n-n.round()).abs()>1e-8 || n < -32768.0 || n>65535.0 {return None;}
    integer_word(p,n.round() as i32)
}
fn base_info(kind:&'static str,name:String)->SourceInfo {
    SourceInfo { kind,name,snapshot_id:None,origin:None,completion:None,started_at:None,ended_at:None,
        firmware:None,ratings:[None;3],frequency_mode:None }
}
pub fn snapshot_info(content:&str)->Result<SourceInfo> {
    let c=catalog()?;
    Ok(from_snapshot(Snapshot::from_json(content)?, &c)?.info)
}
fn from_snapshot(s:Snapshot,c:&BTreeMap<String,ParameterRecord>)->Result<Source> {
    let mut info=base_info("snapshot",s.name.clone());
    info.snapshot_id=Some(s.snapshot_id.clone()); info.origin=Some(s.connection.origin);
    info.completion=Some(s.completion); info.started_at=Some(s.started_at.to_rfc3339());
    info.ended_at=Some(s.ended_at.to_rfc3339()); info.firmware=s.firmware.clone();
    info.frequency_mode=s.frequency_mode();
    let mut values=BTreeMap::new();
    for r in s.rows() {
        let p=c.get(r.code()).ok_or_else(||invalid("unknown row"))?;
        let v=match r.reading() {
            Reading::Ok{raw,decoded,value,..}=>Value::word(p,*raw,*decoded,*value,"ok"),
            Reading::RawOnly{raw,..}=>{let mut v=Value::absent("raw_only"); v.raw=Some(*raw); v},
            Reading::Failed{failure,exception,..}=>Value::absent(&match failure {
                super::ReadFailure::Timeout=>"timeout".into(),
                super::ReadFailure::ModbusException=>format!("modbus_exception_0x{:02X}",exception.unwrap_or(0)),
                super::ReadFailure::TransportError=>"transport_error".into(),
                super::ReadFailure::InvalidResponse=>"invalid_response".into(),
            }),
            Reading::NotSelected=>Value::absent("not_selected"), Reading::NotRead=>Value::absent("not_read"),
            Reading::Cancelled=>Value::absent("cancelled"), Reading::ExcludedSensitive=>Value::absent("excluded_sensitive"),
        };
        values.insert(r.code().to_owned(),v);
    }
    for (i,code) in RATINGS.iter().enumerate() {
        if let (Some(v),Some(p))=(values.get(*code),c.get(*code)) {
            if let (Some(value),Ok(min),Ok(max))=(v.value,p.min_value.parse::<f64>(),p.max_value.parse::<f64>()) {
                if v.comparable() && value>=min-1e-9 && value<=max+1e-9 { info.ratings[i]=Some(value); }
            }
        }
    }
    Ok(Source{info,values})
}
fn source(input:Input,c:&BTreeMap<String,ParameterRecord>)->Result<Source> {
    match input {
        Input::Snapshot{content}=>from_snapshot(Snapshot::from_json(&content)?,c),
        Input::Ods{content}=>{
            let ods=parse_studio_profile(&content,Some("ПЧ ONI A650M")).map_err(|e|invalid(e.to_string()))?;
            if ods.parameter_set.is_empty(){return Err(invalid("ODS: empty Parameter Set"));}
            let mut values=BTreeMap::new();
            for (code,n) in ods.parameter_set {
                let p=c.get(&code).ok_or_else(||invalid(format!("ODS: unknown parameter {code}")))?;
                if SENSITIVE.contains(&code.as_str()) || classify(p)!=TransferClass::ReviewRequired {continue;}
                let value=match integer_word(p,n) {
                    Some(raw)=>{let (decoded,value)=decode(p,raw)?;Value::word(p,raw,decoded,value,"ods_set")},
                    None=>Value::absent("invalid"),
                };
                values.insert(code,value);
            }
            Ok(Source{info:base_info("ods","ODS · Parameter Set".into()),values})
        }
        Input::Factory=>{
            let mut values=BTreeMap::new();
            for p in c.values() {
                if classify(p)!=TransferClass::ReviewRequired {continue;}
                let v=match default_word(p) {
                    Some(raw)=>{let (decoded,value)=decode(p,raw)?;Value::word(p,raw,decoded,value,"factory")},
                    None=>Value::absent("not_applicable"),
                };
                values.insert(p.param_id.clone(),v);
            }
            Ok(Source{info:base_info("factory","Заводской каталог A650M".into()),values})
        }
    }
}
fn value_for(s:&Source,p:&ParameterRecord)->Value {
    if SENSITIVE.contains(&p.param_id.as_str()){return Value::absent("excluded_sensitive");}
    s.values.get(&p.param_id).cloned().unwrap_or_else(||{
        if s.info.kind!="snapshot" && classify(p)!=TransferClass::ReviewRequired {Value::absent("not_applicable")}
        else {Value::absent("missing")}
    })
}
#[derive(Debug, Clone, Serialize)]
pub struct ComparisonRow {
    pub code:String,pub group:String,pub name:String,pub address:u16,pub unit:String,pub access:String,
    pub transfer:TransferClass,pub a:Value,pub b:Value,pub status:Status,pub delta:Option<f64>,
}
#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub a:SourceInfo,pub b:SourceInfo,pub power:RatingMatch,pub voltage:RatingMatch,pub current:RatingMatch,
    pub physical_sources:bool,pub requires_warning:bool,pub rows:Vec<ComparisonRow>,
}
fn rating(a:Option<f64>,b:Option<f64>)->RatingMatch {
    match(a,b){(Some(a),Some(b)) if (a-b).abs()<1e-9=>RatingMatch::Equal,
        (Some(_),Some(_))=>RatingMatch::Different,_=>RatingMatch::Unknown}
}
pub fn compare(a:Input,b:Input,include_measurements:bool)->Result<Report> {
    let c=catalog()?;let a=source(a,&c)?;let b=source(b,&c)?;
    let mut rows=Vec::new();
    for p in c.values() {
        if !include_measurements && matches!(p.group.as_str(),"U00"|"U01"){continue;}
        let av=value_for(&a,p);let bv=value_for(&b,p);
        let status=if av.not_applicable()||bv.not_applicable(){Status::NotApplicable}
        else if av.incompatible()||bv.incompatible() {Status::Incompatible}
        else {match(av.comparable(),bv.comparable()) {
            (false,false)=>Status::MissingBoth,(false,true)=>Status::MissingA,(true,false)=>Status::MissingB,
            (true,true) if p.param_id=="U00.00" && a.info.frequency_mode!=b.info.frequency_mode=>Status::Incompatible,
            (true,true) if av.raw==bv.raw=>Status::Equal,(true,true)=>Status::Changed,
        }};
        let delta=if matches!(status,Status::Equal|Status::Changed)&&p.data_type!="enum16" {
            av.value.zip(bv.value).map(|(a,b)|a-b)
        }else{None};
        rows.push(ComparisonRow{code:p.param_id.clone(),group:p.group.clone(),name:p.name.clone(),
            address:super::address(p)?,unit:p.unit.clone(),access:p.access.clone(),transfer:classify(p),
            a:av,b:bv,status,delta});
    }
    let power=rating(a.info.ratings[0],b.info.ratings[0]);
    let voltage=rating(a.info.ratings[1],b.info.ratings[1]);
    let current=rating(a.info.ratings[2],b.info.ratings[2]);
    let physical_sources=a.info.origin==Some(Origin::Physical)&&b.info.origin==Some(Origin::Physical);
    let requires_warning=!physical_sources||[power,voltage,current].iter().any(|v|*v!=RatingMatch::Equal);
    Ok(Report{a:a.info,b:b.info,power,voltage,current,physical_sources,requires_warning,rows})
}
fn safe_text(s:&str)->String {
    if s.trim_start().starts_with(['=','+','-','@','\t','\r','\n']) {format!("'{s}")}else{s.into()}
}
fn text<T:ToString>(v:Option<T>)->String{v.map(|v|v.to_string()).unwrap_or_default()}
pub fn report_csv(report:&Report,codes:Option<BTreeSet<String>>)->Result<String>{
    let mut out=csv::WriterBuilder::new().delimiter(b';').from_writer(Vec::new());
    let mut write=|row:Vec<String>|out.write_record(row).map_err(|e|invalid(e.to_string()));
    write(["code","name","group","pdu","access","transfer","unit","status","a_raw","a_value","a_enum","a_quality",
        "b_raw","b_value","b_enum","b_quality","delta_a_b","source_a","source_b","snapshot_id_a","snapshot_id_b",
        "started_a","started_b","ended_a","ended_b","origin_a","origin_b","power_kw_a","power_kw_b","voltage_v_a","voltage_v_b","current_a_a","current_a_b",
        "power_match","voltage_match","current_match","physical_sources","rating_warning"]
        .iter().map(|s|s.to_string()).collect())?;
    for r in &report.rows {
        if codes.as_ref().is_some_and(|c|!c.contains(&r.code)){continue;}
        write(vec![r.code.clone(),safe_text(&r.name),r.group.clone(),format!("0x{:04X}",r.address),r.access.clone(),
            format!("{:?}",r.transfer),safe_text(&r.unit),r.status.as_str().into(),
            text(r.a.raw),text(r.a.value),safe_text(r.a.label.as_deref().unwrap_or("")),r.a.quality.clone(),
            text(r.b.raw),text(r.b.value),safe_text(r.b.label.as_deref().unwrap_or("")),r.b.quality.clone(),text(r.delta),
            safe_text(&format!("{}: {}",report.a.kind,report.a.name)),safe_text(&format!("{}: {}",report.b.kind,report.b.name)),
            safe_text(report.a.snapshot_id.as_deref().unwrap_or("")),safe_text(report.b.snapshot_id.as_deref().unwrap_or("")),
            safe_text(report.a.started_at.as_deref().unwrap_or("")),safe_text(report.b.started_at.as_deref().unwrap_or("")),
            safe_text(report.a.ended_at.as_deref().unwrap_or("")),safe_text(report.b.ended_at.as_deref().unwrap_or("")),
            report.a.origin.map(|v|format!("{v:?}")).unwrap_or_default(),report.b.origin.map(|v|format!("{v:?}")).unwrap_or_default(),
            text(report.a.ratings[0]),text(report.b.ratings[0]),text(report.a.ratings[1]),text(report.b.ratings[1]),text(report.a.ratings[2]),text(report.b.ratings[2]),
            format!("{:?}",report.power),format!("{:?}",report.voltage),format!("{:?}",report.current),report.physical_sources.to_string(),report.requires_warning.to_string()])?;
    }
    drop(write);
    let bytes=out.into_inner().map_err(|e|invalid(e.to_string()))?;
    let csv=String::from_utf8(bytes).map_err(|e|invalid(e.to_string()))?;
    Ok(format!("\u{feff}{csv}"))
}
#[cfg(test)]
mod tests{
    use super::*;
    use crate::snapshot::{SnapshotBuilder,Connection,Transport};
    use chrono::Utc;
    fn snap(power:u16,timeout:Option<u16>,mode:Option<u16>)->Input{
        let mut b=SnapshotBuilder::new("test".into(),"test".into(),None,Connection{
            origin:Origin::Physical,transport:Transport::ModbusTcp,endpoint:"test".into(),unit_id:1,session_id:1},
            ["F15".into(),"U00".into()].into_iter().collect(),Utc::now()).unwrap();
        b.record_word(1,"F00.20",power,Utc::now(),1).unwrap();
        b.record_word(1,"F00.21",380,Utc::now(),1).unwrap();
        b.record_word(1,"F00.22",320,Utc::now(),1).unwrap();
        if let Some(v)=timeout{b.record_word(1,"F15.03",v,Utc::now(),1).unwrap();}
        if let Some(v)=mode{b.record_word(1,"F15.08",v,Utc::now(),1).unwrap();}
        b.record_word(1,"U00.00",0xEC78,Utc::now(),1).unwrap();
        Input::Snapshot{content:b.finish(Completion::Cancelled,Utc::now()).unwrap().to_json().unwrap()}
    }
    fn row<'a>(r:&'a Report,code:&str)->&'a ComparisonRow{r.rows.iter().find(|r|r.code==code).unwrap()}
    #[test]fn raw_zero_missing_and_power(){
        let r=compare(snap(150,Some(0),Some(0)),snap(220,None,Some(0)),false).unwrap();
        assert_eq!(row(&r,"F15.03").status,Status::MissingB);
        assert_eq!(row(&r,"F15.03").a.raw,Some(0));
        assert_eq!(r.power,RatingMatch::Different);assert!(r.requires_warning);
        assert_eq!(row(&r,"F00.20").transfer,TransferClass::ReadOnly);
        assert!(!r.rows.iter().any(|r|r.group=="U00"));
        let r=compare(snap(150,Some(20),Some(0)),snap(150,Some(50),Some(0)),true).unwrap();
        assert_eq!(row(&r,"F15.03").status,Status::Changed);
        assert!((row(&r,"F15.03").delta.unwrap()+3.0).abs()<1e-9);
        assert_eq!(row(&r,"U00.00").status,Status::Equal);
    }
    #[test]fn frequency_context_and_factory(){
        let r=compare(snap(150,Some(0),None),snap(150,Some(0),Some(0)),true).unwrap();
        assert_eq!(row(&r,"U00.00").status,Status::Incompatible);
        assert_eq!(row(&r,"U00.00").a.raw,Some(0xEC78));
        assert_eq!(row(&r,"U00.00").a.value,None);
        let r=compare(snap(150,Some(0),Some(1)),snap(150,Some(0),Some(0)),true).unwrap();
        assert_eq!(row(&r,"U00.00").status,Status::Incompatible);
        assert_eq!(row(&r,"F15.08").status,Status::Changed);
        assert!(row(&r,"F15.08").a.label.is_some());
        assert_eq!(row(&r,"F15.08").delta,None);
        let r=compare(snap(150,Some(0),Some(0)),Input::Factory,false).unwrap();
        assert_eq!(row(&r,"F15.03").status,Status::Equal);
        assert_eq!(row(&r,"F00.20").status,Status::NotApplicable);
        assert_eq!(r.power,RatingMatch::Unknown);
    }
    #[test]fn ods_uses_only_set_and_redacts_sensitive(){
        let ods="[General]\nModel = ПЧ ONI A650M\n[Parameter Set]\nF15.03=20\nF00.00=12345\nF00.20=150\n[Parameter Read]\nF15.04=99\n";
        let r=compare(snap(150,Some(20),Some(0)),Input::Ods{content:ods.into()},false).unwrap();
        assert_eq!(row(&r,"F15.03").status,Status::Equal);
        assert_eq!(row(&r,"F15.04").b.raw,None);
        assert_eq!(row(&r,"F00.00").b.raw,None);
        assert_eq!(row(&r,"F00.20").b.raw,None);
        assert_eq!(r.power,RatingMatch::Unknown);
        let csv=report_csv(&r,Some(["F15.03".into()].into_iter().collect())).unwrap();
        assert!(csv.contains("F15.03"));assert!(!csv.contains("F15.04"));assert!(!csv.contains("12345"));
    }
}

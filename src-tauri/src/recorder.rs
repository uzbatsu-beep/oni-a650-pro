//! Bounded, passive diagnostic recorder. The actor never performs disk I/O.
//! One producer per connection, one storage worker. No bus commands here.
use chrono::Utc;
use serde::{Deserialize,Serialize};
use serde_json::{json,Value};
use std::{collections::{BTreeMap,VecDeque},fs::{File,OpenOptions},io::{BufRead,BufReader,BufWriter,Write},path::Path,
 sync::{Arc,Mutex,mpsc::{self,SyncSender,TrySendError,RecvTimeoutError},atomic::{AtomicBool,AtomicU64,AtomicU8,Ordering}},time::{Duration,Instant}};

pub const LIMIT:u64=100*1024*1024;
const QUEUE:usize=4096;
const LINE:usize=32768;
const FOOTER:u64=16384;
#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum Mode{Diagnostic,Telemetry,Full}
#[derive(Debug,Clone,Serialize,Deserialize)]
pub struct Header{
    pub recording_id:String,pub session_id:u64,pub model:String,pub origin:String,pub transport:String,
    pub endpoint:String,pub unit_id:u8,pub mode:Mode,pub name:String,
}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize)]
#[serde(rename_all="snake_case")]
pub enum Reason{Recording=0,UserStop=1,SessionChanged=2,QueueFull=3,SizeLimit=4,StorageError=5}
impl Reason{
    fn from(n:u8)->Self{match n{0=>Self::Recording,1=>Self::UserStop,2=>Self::SessionChanged,3=>Self::QueueFull,4=>Self::SizeLimit,_=>Self::StorageError}}
}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize)]
#[serde(rename_all="snake_case")]
pub enum Outcome{Ok,Timeout,CrcError,MbapError,ModbusException,InvalidResponse,TransportError,Rejected,WriteUnknown}
#[derive(Debug,Clone,Default,Serialize)]
pub struct Stats{
    pub attempts:u64,pub tx:u64,pub rx:u64,pub successful:u64,pub errors:u64,pub timeout:u64,
    pub crc_error:u64,pub mbap_error:u64,pub modbus_exception:u64,pub invalid_response:u64,pub transport_error:u64,
    pub write_unknown:u64,pub rejected:u64,pub rtt_min_us:Option<u64>,pub rtt_avg_us:Option<f64>,pub rtt_p95_us:Option<u64>,
    pub rtt_max_us:Option<u64>,pub sample_interval_us:Option<u64>,
}
#[derive(Debug,Clone,Serialize)]
pub struct Status{
    pub header:Header,pub path:String,pub phase:String,pub reason:Reason,pub bytes:u64,pub records:u64,
    pub dropped:u64,pub stats:Stats,pub recent:Vec<Value>,pub error:Option<String>,
}
struct Shared{stop:AtomicU8,finished:AtomicBool,dropped:AtomicU64,status:Mutex<Status>}
#[derive(Clone)]
pub struct Handle(Arc<Shared>);
impl Handle{
    pub fn status(&self)->Result<Status,String>{
        let mut s=self.0.status.lock().map_err(|e|e.to_string())?.clone();
        s.dropped=self.0.dropped.load(Ordering::Acquire);
        if s.phase=="recording" && self.0.stop.load(Ordering::Acquire)!=0{s.phase="finalizing".into();}
        Ok(s)
    }
    pub fn active(&self)->bool{!self.0.finished.load(Ordering::Acquire)}
}
#[derive(Debug)]
pub struct Exchange{
    pub fc:u8,pub address:u16,pub count:u16,pub attempted:bool,pub sent:bool,pub received:bool,
    pub outcome:Outcome,pub exception:Option<u8>,pub tx:Option<String>,pub rx:Option<String>,
    pub values:Vec<u16>,pub rtt_us:Option<u64>,pub source:&'static str,pub connected:bool,
    pub write_unverified:bool,
}
enum Payload{Exchange(Exchange),Event(&'static str,Value),Operation(&'static str,Value),Marker(String)}
struct Item{ts:String,elapsed_us:u64,payload:Payload}
pub struct Recorder{
    handle:Handle,tx:Option<SyncSender<Item>>,origin:Instant,session_id:u64,recording_id:String,
}
impl Recorder{
    pub fn start(path:&Path,header:Header)->Result<Self,String>{Self::start_with_limit(path,header,LIMIT,QUEUE)}
    fn start_with_limit(path:&Path,header:Header,limit:u64,queue:usize)->Result<Self,String>{
        if header.name.trim().is_empty()||header.name.len()>256||header.endpoint.len()>1024{return Err("Некорректное имя или адрес".into());}
        if !path.to_string_lossy().to_ascii_lowercase().ends_with(".odrec.jsonl"){return Err("Требуется .odrec.jsonl".into());}
        // Never overwrite a completed or partial recording.
        let file=OpenOptions::new().write(true).create_new(true).open(path).map_err(|e|e.to_string())?;
        let mut writer=BufWriter::new(file);
        let first=json!({"type":"header","schema_version":1,"app_version":env!("CARGO_PKG_VERSION"),
            "started_at":Utc::now().to_rfc3339(),"header":header});
        let bytes=write_line(&mut writer,&first).map_err(|e|e.to_string())?;
        writer.flush().map_err(|e|e.to_string())?;
        let status=Status{header:header.clone(),path:path.display().to_string(),phase:"recording".into(),reason:Reason::Recording,
            bytes,records:0,dropped:0,stats:Stats::default(),recent:vec![],error:None};
        let shared=Arc::new(Shared{stop:AtomicU8::new(0),finished:AtomicBool::new(false),dropped:AtomicU64::new(0),status:Mutex::new(status)});
        let (tx,rx)=mpsc::sync_channel(queue);
        let worker=shared.clone();let mode=header.mode;let session_id=header.session_id;
        std::thread::Builder::new().name("recorder-storage".into()).spawn(move||storage(writer,rx,worker,mode,session_id,bytes,limit))
            .map_err(|e|e.to_string())?;
        Ok(Self{handle:Handle(shared),tx:Some(tx),origin:Instant::now(),session_id,recording_id:header.recording_id})
    }
    pub fn handle(&self)->Handle{self.handle.clone()}
    pub fn session_id(&self)->u64{self.session_id}
    pub fn recording_id(&self)->&str{&self.recording_id}
    pub fn accepting(&self)->bool{self.handle.0.stop.load(Ordering::Acquire)==0&&!self.handle.0.finished.load(Ordering::Acquire)}
    fn send(&mut self,payload:Payload){
        if self.handle.0.stop.load(Ordering::Acquire)!=0{self.tx.take();return;}
        if let Some(tx)=&self.tx{
            let item=Item{ts:Utc::now().to_rfc3339(),elapsed_us:self.origin.elapsed().as_micros() as u64,payload};
            match tx.try_send(item){
                Ok(())=>{},
                Err(TrySendError::Full(_))=>{self.handle.0.dropped.fetch_add(1,Ordering::Relaxed);self.finish(Reason::QueueFull);},
                Err(TrySendError::Disconnected(_))=>{self.handle.0.dropped.fetch_add(1,Ordering::Relaxed);self.finish(Reason::StorageError);}
            }
        }
    }
    pub fn exchange(&mut self,mut x:Exchange){
        // Entire overlapping transaction is redacted, including EEPROM mirror and error payload.
        if sensitive(x.address,x.count){x.tx=None;x.rx=None;x.values.clear();}
        self.send(Payload::Exchange(x));
    }
    pub fn event(&mut self,name:&'static str,details:Value){self.send(Payload::Event(name,details));}
    pub fn operation(&mut self,name:&'static str,details:Value){self.send(Payload::Operation(name,details));}
    pub fn marker(&mut self,text:String)->Result<(),String>{
        if text.trim().is_empty()||text.len()>1024{return Err("Отметка: 1–1024 байта".into());}
        if self.handle.0.stop.load(Ordering::Acquire)!=0||self.tx.is_none(){return Err("Запись не активна".into());}
        self.send(Payload::Marker(text));if !self.accepting(){Err("Запись прервана; отметка не подтверждена".into())}else{Ok(())}
    }
    pub fn finish(&mut self,reason:Reason){
        let _=self.handle.0.stop.compare_exchange(0,reason as u8,Ordering::AcqRel,Ordering::Acquire);
        self.tx.take();
    }
}
impl Drop for Recorder{fn drop(&mut self){self.finish(Reason::UserStop);}}
pub fn sensitive(address:u16,count:u16)->bool{
    let a=u32::from(address);let end=a+u32::from(count.max(1));
    [0,0x13,0x18,0x8000,0x8013,0x8018].into_iter().any(|s|a<=s&&s<end)
}
pub fn frequency(raw:u16,mode:Option<u16>)->Option<f64>{
    match mode{Some(0)=>Some(f64::from(raw as i16)/100.0),Some(1)=>Some(f64::from(raw)/100.0),_=>None}
}
struct Acc{
    stats:Stats,hist:Vec<u64>,sum:u128,n:u64,freq_mode:Option<u16>,
    previous:BTreeMap<u16,u16>,connected:Option<bool>,last_frequency:Option<u64>,recent:VecDeque<Value>,
}
impl Acc{
    fn new()->Self{Self{stats:Stats::default(),hist:vec![0;60001],sum:0,n:0,freq_mode:None,previous:BTreeMap::new(),
        connected:None,last_frequency:None,recent:VecDeque::new()}}
    fn count(&mut self,x:&Exchange){
        let s=&mut self.stats;s.attempts+=u64::from(x.attempted);s.tx+=u64::from(x.sent);s.rx+=u64::from(x.received);
        if x.outcome==Outcome::Ok{
            s.successful+=1;
            if let Some(us)=x.rtt_us{self.n+=1;self.sum+=u128::from(us);
                s.rtt_min_us=Some(s.rtt_min_us.map_or(us,|v|v.min(us)));s.rtt_max_us=Some(s.rtt_max_us.map_or(us,|v|v.max(us)));
                s.rtt_avg_us=Some(self.sum as f64/self.n as f64);
                self.hist[((us+999)/1000).min(60000) as usize]+=1;
            }
        }else{
            s.errors+=1;
            if x.write_unverified{s.write_unknown+=1;}
            match x.outcome{Outcome::Timeout=>s.timeout+=1,Outcome::CrcError=>s.crc_error+=1,Outcome::MbapError=>s.mbap_error+=1,
                Outcome::ModbusException=>s.modbus_exception+=1,Outcome::InvalidResponse=>s.invalid_response+=1,
                Outcome::TransportError=>s.transport_error+=1,Outcome::WriteUnknown=>{},Outcome::Rejected=>s.rejected+=1,_=>{}}
        }
    }
    fn p95(&mut self){if self.n>0{let rank=(self.n.saturating_mul(95)+99)/100;let mut n=0;
        for (i,c) in self.hist.iter().enumerate(){n+=c;if n>=rank{self.stats.rtt_p95_us=Some(i as u64*1000);break;}}}}
    fn events(&mut self,item:Item,mode:Mode)->Vec<Value>{
        let mut rows=Vec::new();
        let mut add=|typ:&str,data:Value|rows.push(json!({"type":typ,"ts":item.ts,"elapsed_us":item.elapsed_us,"data":data}));
        match item.payload{
            Payload::Event(name,details)=>add("event",json!({"name":name,"details":details})),
            Payload::Operation(name,details)=>add("operation",json!({"name":name,"details":details})),
            Payload::Marker(text)=>add("marker",json!({"text":text})),
            Payload::Exchange(x)=>{
                self.count(&x);
                if self.connected!=Some(x.connected){add("event",json!({"name":if x.connected{"connection_observed"}else{"connection_lost"},"connected":x.connected}));
                    self.connected=Some(x.connected);
                    if !x.connected{
                        self.previous.clear();self.freq_mode=None;self.last_frequency=None;
                        add("event",json!({"name":"fault_state_unknown"}));
                    }
                }
                let redacted=sensitive(x.address,x.count);
                if x.outcome!=Outcome::Ok||mode==Mode::Full{
                    let raw=mode==Mode::Full&&!redacted;
                    add("communication",json!({"fc":x.fc,"address":x.address,"count":x.count,
                        "outcome":x.outcome,"exception":x.exception,"attempted":x.attempted,"sent":x.sent,"received":x.received,
                        "rtt_us":x.rtt_us,"source":x.source,"redacted":redacted,"write_unverified":x.write_unverified,
                        "tx_hex":if raw{x.tx.as_deref()}else{None},"rx_hex":if raw{x.rx.as_deref()}else{None}}));
                }
                if x.fc==6||(x.fc==3&&x.source=="actor"){
                    add("operation",json!({"name":if x.fc==6{"fc06_result"}else{"fc03_result"},"fc":x.fc,"address":x.address,"count":x.count,
                        "outcome":x.outcome,"write_unverified":x.write_unverified,"source":x.source,"redacted":redacted,
                        "values":if !redacted&&x.outcome==Outcome::Ok{Some(&x.values)}else{None}}));
                }
                if x.fc==3&&x.outcome!=Outcome::Ok&&mode!=Mode::Diagnostic{
                    for offset in 0..x.count.min(8){
                        if let Some(address)=x.address.checked_add(offset){
                            if !redacted&&matches!(address,0x3000..=0x3006|0x2100..=0x2103){
                                add("telemetry",json!({"address":address,"raw":null,"value":null,"quality":"failed","outcome":x.outcome,"source":x.source}));
                            }
                        }
                    }
                }
                if x.outcome!=Outcome::Ok{
                    if x.fc==3 && x.address<=0x0f08 && u32::from(x.address)+u32::from(x.count)>0x0f08{self.freq_mode=None;}
                    if x.fc==3 && x.address<=0x2102 && u32::from(x.address)+u32::from(x.count)>0x2102{
                        self.previous.remove(&0x2102);add("event",json!({"name":"fault_state_unknown"}));
                    }
                    if x.fc==6 && (x.address==0x0f08||x.address==0x8f08){self.freq_mode=None;}
                    return rows;
                }
                if x.fc==6{
                    if x.address==0x0f08||x.address==0x8f08{self.freq_mode=None;}
                    return rows;
                }
                if redacted{return rows;}
                for (offset,&raw) in x.values.iter().enumerate(){
                    let Some(address)=x.address.checked_add(offset as u16)else{continue};
                    if address==0x0f08{self.freq_mode=if raw<=1{Some(raw)}else{None};add("event",json!({"name":"frequency_mode_observed","raw":raw,"frequency_mode":self.freq_mode}));}
                    if matches!(address,0x2100..=0x2103){
                        let prev=self.previous.insert(address,raw);
                        if prev!=Some(raw){
                            let name=match address{
                                0x2102 if raw==0 && prev.is_some_and(|v|v!=0)=>"fault_cleared",
                                0x2102 if raw==0=>"fault_none_observed",0x2102 if prev.is_some()=>"fault_changed",
                                0x2102=>"fault_observed",0x2100=>"state_observed",0x2101=>"status_observed",_=>"warning_observed"};
                            add("event",json!({"name":name,"address":address,"raw":raw,"previous":prev}));
                        }
                    }
                    if address==0x3000&&x.source=="monitor"{self.stats.sample_interval_us=self.last_frequency.map(|t|item.elapsed_us.saturating_sub(t));self.last_frequency=Some(item.elapsed_us);}
                    if mode!=Mode::Diagnostic && (matches!(address,0x3000..=0x3006|0x2100..=0x2103)){
                        let (value,unit)=match address{0x3000=>(frequency(raw,self.freq_mode),"Hz"),0x3001=>(Some(f64::from(raw)/100.0),"Hz"),
                            0x3003=>(Some(f64::from(raw)/10.0),"A"),0x3004=>(Some(f64::from(raw)/10.0),"kW"),
                            0x3002|0x3006=>(Some(f64::from(raw)),"V"),0x3005=>(Some(f64::from(raw)),"rpm"),_=>(Some(f64::from(raw)),"")};
                        add("telemetry",json!({"address":address,"raw":raw,"value":value,"unit":unit,"quality":if value.is_some(){"ok"}else{"raw_only"},
                            "frequency_mode":if address==0x3000{self.freq_mode}else{None},"source":x.source,"rtt_us":x.rtt_us}));
                    }
                }
            }
        }
        rows
    }
}
fn line(v:&Value)->Result<Vec<u8>,String>{let mut b=serde_json::to_vec(v).map_err(|e|e.to_string())?;b.push(b'\n');if b.len()>LINE{return Err("Слишком длинная запись".into());}Ok(b)}
fn write_line(w:&mut impl Write,v:&Value)->Result<u64,String>{let b=line(v)?;w.write_all(&b).map_err(|e|e.to_string())?;Ok(b.len() as u64)}
fn storage(mut w:BufWriter<File>,rx:mpsc::Receiver<Item>,shared:Arc<Shared>,mode:Mode,session:u64,mut bytes:u64,limit:u64){
    let mut acc=Acc::new();let mut seq=0u64;let mut last=Instant::now();let mut error=None;let mut terminal=None;
    'outer:loop{
        match rx.recv_timeout(Duration::from_millis(100)){
            Ok(item)=>{
                // One transaction can produce multiple records; preserve their correlation.
                let tx_seq=seq+1;
                for mut row in acc.events(item,mode){
                    row["seq"]=json!(seq+1);row["session_id"]=json!(session);row["correlation_seq"]=json!(tx_seq);
                    let b=match line(&row){Ok(b)=>b,Err(e)=>{error=Some(e);break 'outer}};
                    if bytes+b.len() as u64+FOOTER>limit{terminal=Some(Reason::SizeLimit);shared.dropped.fetch_add(1,Ordering::Relaxed);break 'outer;}
                    if let Err(e)=w.write_all(&b){error=Some(e.to_string());break 'outer;}
                    seq+=1;bytes+=b.len() as u64;
                    if row["type"]!="telemetry" && (row["type"]!="communication"||row["data"]["outcome"]!="ok"){
                        acc.recent.push_back(row);if acc.recent.len()>100{acc.recent.pop_front();}
                    }
                }
            }
            Err(RecvTimeoutError::Disconnected)=>break,
            Err(RecvTimeoutError::Timeout)=>{if shared.stop.load(Ordering::Acquire)!=0{break;}}
        }
        if last.elapsed()>=Duration::from_millis(250){
            acc.p95();
            if let Ok(mut s)=shared.status.lock(){s.bytes=bytes;s.records=seq;s.stats=acc.stats.clone();s.recent=acc.recent.iter().cloned().collect();}
            // Flush at most four times per second; sync at finalization.
            if let Err(e)=w.flush(){error=Some(e.to_string());break;}
            last=Instant::now();
        }
    }
    if error.is_some(){terminal=Some(Reason::StorageError);}
    if let Some(r)=terminal{shared.stop.store(r as u8,Ordering::Release);}
    // Stop accepting events before draining discarded queue after an early terminal error.
    if terminal.is_some(){while rx.try_recv().is_ok(){shared.dropped.fetch_add(1,Ordering::Relaxed);}}
    let mut reason=Reason::from(shared.stop.load(Ordering::Acquire));if reason==Reason::Recording{reason=Reason::UserStop;}
    acc.p95();let dropped=shared.dropped.load(Ordering::Acquire);
    if error.is_none(){
        let footer=json!({"type":"footer","ended_at":Utc::now().to_rfc3339(),"reason":reason,"records":seq,"dropped":dropped,"stats":acc.stats});
        match write_line(&mut w,&footer).and_then(|n|{w.flush().and_then(|_|w.get_ref().sync_all()).map_err(|e|e.to_string())?;Ok(n)}){
            Ok(n)=>bytes+=n,Err(e)=>{error=Some(e);reason=Reason::StorageError;}
        }
    }
    shared.stop.store(reason as u8,Ordering::Release);
    if let Ok(mut s)=shared.status.lock(){s.phase=if error.is_some(){"failed"}else if reason==Reason::UserStop||reason==Reason::SessionChanged{"completed"}else{"interrupted"}.into();
        s.reason=reason;s.bytes=bytes;s.records=seq;s.stats=acc.stats;s.recent=acc.recent.into_iter().collect();s.error=error;}
    shared.finished.store(true,Ordering::Release);
}

#[derive(Debug,Serialize)]
pub struct Page{pub header:Value,pub footer:Option<Value>,pub rows:Vec<Value>,pub total:u64,pub incomplete:bool}
/// Bounded streaming validation. A damaged trailing line is recoverable; interior damage is not silently skipped.
fn scan(path:&Path,mut visit:impl FnMut(Value)->Result<(),String>)->Result<(Value,Option<Value>),String>{
    let file=File::open(path).map_err(|e|e.to_string())?;
    if file.metadata().map_err(|e|e.to_string())?.len()>LIMIT{return Err("Файл больше 100 МиБ".into());}
    let mut reader=BufReader::new(file);let mut buf=Vec::new();let mut header=None;let mut footer=None;let mut seq=0u64;let mut elapsed=0;let mut bytes=0u64;
    loop{
        buf.clear();
        // cap each line before allocating an untrusted length.
        let n=std::io::Read::take(&mut reader,(LINE+1) as u64).read_until(b'\n',&mut buf).map_err(|e|e.to_string())?;
        if n==0{break;}bytes+=n as u64;
        if bytes>LIMIT||n>LINE{return Err("Лимит записи превышен".into());}
        if buf.last()!=Some(&b'\n'){if footer.is_some(){return Err("Данные после footer".into());}break;}
        let v:Value=serde_json::from_slice(&buf).map_err(|e|e.to_string())?;
        match v["type"].as_str(){
            Some("header") if header.is_none()&&seq==0=>{if v["schema_version"]!=1{return Err("Неизвестная версия".into());}
                let h:Header=serde_json::from_value(v["header"].clone()).map_err(|e|e.to_string())?;
                if h.model!="A650M"||!matches!(h.origin.as_str(),"physical"|"simulator")||!(1..=247).contains(&h.unit_id){return Err("Несовместимый заголовок".into());}header=Some(v);}
            Some("footer") if header.is_some()&&footer.is_none()=>{if v["records"].as_u64()!=Some(seq){return Err("Неверное число записей".into());}footer=Some(v);}
            Some("telemetry"|"communication"|"event"|"operation"|"marker") if header.is_some()&&footer.is_none()=>{
                if v["seq"].as_u64()!=Some(seq+1)||v["session_id"]!=header.as_ref().unwrap()["header"]["session_id"]{return Err("Нарушен порядок или сеанс".into());}
                let t=v["elapsed_us"].as_u64().ok_or("Нет времени")?;if t<elapsed{return Err("Немонотонное время".into());}elapsed=t;seq+=1;
                let d=&v["data"];
                if let Some(a)=d["address"].as_u64().and_then(|x|u16::try_from(x).ok()){
                    let n=d["count"].as_u64().and_then(|x|u16::try_from(x).ok()).unwrap_or(1);
                    if sensitive(a,n)&&["raw","value","values","tx_hex","rx_hex"].iter().any(|k|!d[*k].is_null()){
                        return Err("Запись содержит защищённые значения".into());
                    }
                }
                visit(v)?;
            }
            _=>return Err("Неверная структура записи".into())
        }
    }
    Ok((header.ok_or("Нет заголовка")?,footer))
}
pub fn page(path:&Path,kind:&str,offset:u64)->Result<Page,String>{
    let mut rows=Vec::new();let mut total=0;
    let (header,footer)=scan(path,|v|{if kind=="all"||v["type"]==kind{if total>=offset&&rows.len()<250{rows.push(v);}total+=1;}Ok(())})?;
    Ok(Page{header,incomplete:footer.is_none(),footer,rows,total})
}
pub fn export_csv(path:&Path,kind:&str,out:&mut impl Write)->Result<(),String>{
    let mut w=csv::WriterBuilder::new().delimiter(b';').from_writer(out);
    w.write_record(["seq","ts","elapsed_us","session_id","type","address","raw","value","unit","quality","outcome","data_json"]).map_err(|e|e.to_string())?;
    scan(path,|v|{if kind=="all"||v["type"]==kind{
        let d=&v["data"];let fields=[&v["seq"],&v["ts"],&v["elapsed_us"],&v["session_id"],&v["type"],&d["address"],&d["raw"],&d["value"],&d["unit"],&d["quality"],&d["outcome"],d];
        let cells=fields.iter().map(|v|{if v.is_null(){String::new()}else if let Some(s)=v.as_str(){if s.trim_start().starts_with(['=','+','-','@','\t','\r','\n']){format!("'{s}")}else{s.into()}}else{v.to_string()}});
        w.write_record(cells).map_err(|e|e.to_string())?;}Ok(())})?;
    w.flush().map_err(|e|e.to_string())
}
#[cfg(test)]
mod tests{
    use super::*;
    fn header(mode:Mode)->Header{Header{recording_id:"test".into(),session_id:1,model:"A650M".into(),origin:"simulator".into(),transport:"simulator".into(),endpoint:"test".into(),unit_id:1,mode,name:"test".into()}}
    fn exchange(address:u16,values:Vec<u16>)->Exchange{Exchange{fc:3,address,count:values.len() as u16,attempted:true,sent:true,received:true,outcome:Outcome::Ok,exception:None,tx:Some("SECRET_TX".into()),rx:Some("SECRET_RX".into()),values,rtt_us:Some(12000),source:"monitor",connected:true,write_unverified:false}}
    fn wait(h:&Handle)->Status{let end=Instant::now()+Duration::from_secs(5);loop{let s=h.status().unwrap();if !matches!(s.phase.as_str(),"recording"|"finalizing"){return s;}assert!(Instant::now()<end);std::thread::sleep(Duration::from_millis(10));}}
    #[test]fn signed_context_modes_and_redaction(){
        let dir=tempfile::tempdir().unwrap();let p=dir.path().join("test.odrec.jsonl");
        let mut r=Recorder::start(&p,header(Mode::Full)).unwrap();let h=r.handle();
        r.exchange(exchange(0x3000,vec![60536]));r.exchange(exchange(0x0f08,vec![0]));r.exchange(exchange(0x3000,vec![60536]));
        r.exchange(exchange(0x12,vec![123,54321]));r.finish(Reason::UserStop);let s=wait(&h);
        assert_eq!(s.stats.successful,4);assert_eq!(s.stats.rtt_p95_us,Some(12000));
        let page=page(&p,"telemetry",0).unwrap();assert!(!page.incomplete);assert_eq!(page.rows[0]["data"]["quality"],"raw_only");
        assert_eq!(page.rows[1]["data"]["value"],-50.0);
        let all=std::fs::read_to_string(&p).unwrap();assert!(!all.contains("54321"));
        let redacted=super::page(&p,"communication",0).unwrap().rows.into_iter().find(|v|v["data"]["address"]==18).unwrap();
        assert!(redacted["data"]["tx_hex"].is_null());assert!(redacted["data"]["rx_hex"].is_null());
    }
    #[test]fn size_and_partial(){
        let dir=tempfile::tempdir().unwrap();let p=dir.path().join("small.odrec.jsonl");
        let mut r=Recorder::start_with_limit(&p,header(Mode::Full),FOOTER+800,16).unwrap();let h=r.handle();
        for _ in 0..8{r.exchange(exchange(0x3000,vec![0]));}
        let s=wait(&h);assert_eq!(s.reason,Reason::SizeLimit);assert!(s.bytes<=FOOTER+800);
        let q=dir.path().join("partial.odrec.jsonl");let mut lines=std::fs::read_to_string(&p).unwrap().lines().filter(|l|!l.contains("\"type\":\"footer\"")).collect::<Vec<_>>().join("\n");lines.push_str("\n{\"broken\"");
        std::fs::write(&q,lines).unwrap();assert!(page(&q,"all",0).unwrap().incomplete);
    }
    #[test]fn deterministic_queue_full_and_file_create_failure(){
        let dir=tempfile::tempdir().unwrap();let p=dir.path().join("exists.odrec.jsonl");
        std::fs::write(&p,b"original").unwrap();
        assert!(Recorder::start(&p,header(Mode::Full)).is_err());assert_eq!(std::fs::read(&p).unwrap(),b"original");
        let bad=dir.path().join("missing").join("test.odrec.jsonl");assert!(Recorder::start(&bad,header(Mode::Full)).is_err());
        let shared=Arc::new(Shared{stop:AtomicU8::new(0),finished:AtomicBool::new(false),dropped:AtomicU64::new(0),
            status:Mutex::new(Status{header:header(Mode::Full),path:"test".into(),phase:"recording".into(),reason:Reason::Recording,
                bytes:0,records:0,dropped:0,stats:Stats::default(),recent:vec![],error:None})});
        let (tx,rx)=mpsc::sync_channel(1);
        let mut rec=Recorder{handle:Handle(shared.clone()),tx:Some(tx),origin:Instant::now(),session_id:1,recording_id:"test".into()};
        rec.exchange(exchange(0x3000,vec![0]));rec.exchange(exchange(0x3000,vec![1]));
        assert_eq!(Reason::from(shared.stop.load(Ordering::Acquire)),Reason::QueueFull);
        assert_eq!(shared.dropped.load(Ordering::Acquire),1);assert!(rx.try_recv().is_ok());assert!(rx.try_recv().is_err());
    }
    #[test]fn diagnostic_has_no_telemetry_and_fault_clear_is_observed(){
        let dir=tempfile::tempdir().unwrap();let p=dir.path().join("diag.odrec.jsonl");let mut r=Recorder::start(&p,header(Mode::Diagnostic)).unwrap();let h=r.handle();
        r.exchange(exchange(0x2102,vec![18]));r.exchange(exchange(0x2102,vec![0]));r.finish(Reason::SessionChanged);
        assert_eq!(wait(&h).reason,Reason::SessionChanged);let page=page(&p,"all",0).unwrap();
        assert!(page.rows.iter().any(|v|v["data"]["name"]=="fault_cleared"));assert!(!page.rows.iter().any(|v|v["type"]=="telemetry"));
    }
}

//! One native snapshot job, using one existing actor transaction at a time.
//! Lock order: start takes manager then actor; worker never holds both.
use super::{Completion, Connection, Origin, ReadFailure, SnapshotBuilder, Transport};
use crate::actor::{DriveSession, EthernetProtocol};
use chrono::Utc;
use serde::Serialize;
use std::collections::{BTreeMap,BTreeSet};
use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}};
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase { Acquiring, Finalizing, Completed, Cancelled, Interrupted, Failed }
impl Phase {
    fn active(self) -> bool { matches!(self, Self::Acquiring | Self::Finalizing) }
}
#[derive(Debug, Clone, Serialize)]
pub struct JobStatus {
    pub job_id: u64,
    pub session_id: u64,
    pub phase: Phase,
    pub total: usize,
    pub attempted: usize,
    pub succeeded: usize,
    pub failed: usize,
    pub current_code: Option<String>,
    pub elapsed_ms: u64,
    pub completion: Option<Completion>,
    pub error: Option<String>,
}
struct Job {
    status: JobStatus,
    cancel: Arc<AtomicBool>,
    result: Option<String>,
    claimed: bool,
}
#[derive(Default)]
struct Inner { next_id: u64, job: Option<Job>, retained: BTreeMap<u64,String> }
#[derive(Debug,Serialize)]
pub struct PendingJobs { pub current:Option<JobStatus>,pub retained:Vec<u64> }
#[derive(Clone, Default)]
pub struct JobManager { inner: Arc<Mutex<Inner>> }
impl JobManager {
    pub fn start(&self, drive: Arc<Mutex<DriveSession>>, session_id: u64, name: String,
        groups: BTreeSet<String>, firmware: Option<String>) -> Result<u64, String> {
        let mut inner = self.inner.lock().map_err(|e| e.to_string())?;
        if inner.job.as_ref().is_some_and(|j| j.status.phase.active()) {
            return Err("Снимок уже выполняется".into());
        }
        if inner.job.as_ref().is_some_and(|j|j.result.is_some()&&!j.claimed) {
            return Err("Сначала получите предыдущий снимок".into());
        }
        if inner.retained.len()>=24 {return Err("Сохраните или закройте несохранённые снимки".into());}
        if name.len() > 256 || firmware.as_ref().is_some_and(|s| s.len() > 128) {
            return Err("Имя снимка или версия прошивки слишком длинные".into());
        }
        let id = inner.next_id.checked_add(1).filter(|v| *v <= 9_007_199_254_740_991)
            .ok_or("Исчерпаны идентификаторы снимков")?;
        let mut actor = drive.lock().map_err(|e| e.to_string())?;
        actor.require_session(session_id)?;
        let st = actor.status_dto();
        if !st.simulated && !st.connected { return Err("ПЧ не подключён".into()); }
        let (origin, transport, endpoint) = if st.simulated {
            (Origin::Simulator, Transport::Simulator, "simulator".into())
        } else if let Some(endpoint) = st.ethernet_endpoint {
            let transport = match st.ethernet_protocol { Some(EthernetProtocol::ModbusTcp) => Transport::ModbusTcp,
                _ => Transport::RtuOverTcp };
            (Origin::Physical, transport, endpoint.to_string())
        } else {
            (Origin::Physical, Transport::SerialRtu,
                format!("{} · {} · {}", st.port_name, st.baud_rate, st.frame_format))
        };
        let now = Utc::now();
        let snapshot_id=format!("{}-{}", now.timestamp_nanos_opt().unwrap_or_default(), id);
        let builder = SnapshotBuilder::new(snapshot_id.clone(),
            name, firmware, Connection { origin, transport, endpoint, unit_id: st.slave_id, session_id },
            groups, now).map_err(|e| e.to_string())?;
        let mut targets: Vec<_> = builder.targets().map(|(code, address)| (code.to_owned(), address)).collect();
        targets.sort_by_key(|(code, _)| match code.as_str() {
            "F00.20" => 0, "F00.21" => 1, "F00.22" => 2, "F15.08" => 3, _ => 4,
        });
        actor.begin_snapshot(session_id, id)?;
        actor.recorder_event("snapshot_identity",serde_json::json!({"job_id":id,"snapshot_id":snapshot_id}));
        drop(actor);
        let cancel = Arc::new(AtomicBool::new(false));
        inner.next_id = id;
        inner.job = Some(Job { status: JobStatus { job_id: id, session_id, phase: Phase::Acquiring,
            total: targets.len(), attempted: 0, succeeded: 0, failed: 0, current_code: None,
            elapsed_ms: 0, completion: None, error: None }, cancel: cancel.clone(), result: None, claimed:false });
        let manager = self.clone();
        let worker_drive = drive.clone();
        let spawn = std::thread::Builder::new().name(format!("snapshot-{id}")).spawn(move || {
            let started = Instant::now();
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                manager.acquire(&worker_drive, session_id, id, builder, targets, &cancel, started, |_| {})
            })).unwrap_or_else(|_| Err("Snapshot worker panic".into()));
            // Release only this lease; never alter a replacement session.
            if let Ok(mut actor) = worker_drive.lock() {
                if actor.snapshot_owned(session_id,id){actor.recorder_event("snapshot_finished",serde_json::json!({"job_id":id,"snapshot_id":snapshot_id,"completion":result.as_ref().ok().map(|(c,_)|c)}));}
                actor.end_snapshot(session_id, id);
            }
            if let Ok(mut inner) = manager.inner.lock() {
                if let Some(job) = inner.job.as_mut().filter(|j| j.status.job_id == id) {
                    job.status.elapsed_ms = started.elapsed().as_millis() as u64;
                    job.status.current_code = None;
                    match result {
                        Ok((completion, json)) => {
                            job.status.completion = Some(completion);
                            job.status.phase = match completion {
                                Completion::Completed => Phase::Completed, Completion::Cancelled => Phase::Cancelled,
                                Completion::LinkLost | Completion::SessionChanged => Phase::Interrupted,
                            };
                            job.result = Some(json);
                        }
                        Err(error) => { job.status.phase = Phase::Failed; job.status.error = Some(error); }
                    }
                }
            }
        });
        if let Err(e) = spawn {
            if let Ok(mut actor) = drive.lock() { actor.end_snapshot(session_id, id); }
            inner.job = None;
            return Err(e.to_string());
        }
        Ok(id)
    }
    fn update(&self, id: u64, change: impl FnOnce(&mut JobStatus)) -> Result<(), String> {
        let mut inner = self.inner.lock().map_err(|e| e.to_string())?;
        let job = inner.job.as_mut().filter(|j| j.status.job_id == id).ok_or("Неизвестный Job ID")?;
        change(&mut job.status);
        Ok(())
    }
    fn acquire(&self, drive: &Mutex<DriveSession>, session: u64, id: u64,
        mut builder: SnapshotBuilder, targets: Vec<(String, u16)>, cancel: &AtomicBool,
        started: Instant, mut after_transaction: impl FnMut(usize)) -> Result<(Completion, String), String> {
        let mut attempted=0;
        let mut completion = Completion::Completed;
        for (code, address) in targets {
            self.update(id, |s| { s.current_code = Some(code.clone()); })?;
            let mut actor = drive.lock().map_err(|e| e.to_string())?;
            if !actor.snapshot_owned(session, id) { completion = Completion::SessionChanged; break; }
            if cancel.load(Ordering::Acquire) { completion = Completion::Cancelled; break; }
            if !actor.simulated && !actor.connected { completion = Completion::LinkLost; break; }
            // Single transaction; no retry and no automatic reopening within the job.
            let response = actor.read_registers_typed(address, 1);
            let now = Utc::now();
            let connected = actor.simulated || actor.connected;
            drop(actor);
            let ok = match response {
                Ok(response) if response.values.len() == 1 => {
                    builder.record_word(session, &code, response.values[0], now, response.rtt_ms).map_err(|e| e.to_string())?;
                    true
                }
                Ok(_) => {
                    builder.record_failure(session, &code, ReadFailure::InvalidResponse, None,
                        "Unexpected word count".into(), now).map_err(|e| e.to_string())?;
                    completion = Completion::LinkLost;
                    false
                }
                Err(e) => {
                    builder.record_failure(session, &code, e.failure, e.exception, e.detail, now).map_err(|e| e.to_string())?;
                    if !connected || e.failure != ReadFailure::ModbusException { completion = Completion::LinkLost; }
                    false
                }
            };
            self.update(id, |s| {
                s.attempted += 1;
                if ok { s.succeeded += 1; } else { s.failed += 1; }
                s.elapsed_ms = started.elapsed().as_millis() as u64;
            })?;
            attempted+=1;
            after_transaction(attempted);
            if completion != Completion::Completed { break; }
            std::thread::yield_now();
        }
        self.update(id, |s| { s.phase = Phase::Finalizing; s.current_code = None; })?;
        let snap = builder.finish(completion, Utc::now()).map_err(|e| e.to_string())?;
        Ok((completion, snap.to_json().map_err(|e| e.to_string())?))
    }
    pub fn status(&self, id: u64) -> Result<JobStatus, String> {
        let inner = self.inner.lock().map_err(|e| e.to_string())?;
        inner.job.as_ref().filter(|j| j.status.job_id == id).map(|j| j.status.clone()).ok_or("Неизвестный Job ID".into())
    }
    pub fn cancel(&self, id: u64) -> Result<(), String> {
        let inner = self.inner.lock().map_err(|e| e.to_string())?;
        let job = inner.job.as_ref().filter(|j| j.status.job_id == id).ok_or("Неизвестный Job ID")?;
        if job.status.phase == Phase::Acquiring { job.cancel.store(true, Ordering::Release); }
        Ok(())
    }
    pub fn result(&self, id: u64) -> Result<String, String> {
        let inner = self.inner.lock().map_err(|e| e.to_string())?;
        if let Some(json)=inner.retained.get(&id){return Ok(json.clone());}
        let job = inner.job.as_ref().filter(|j| j.status.job_id == id).ok_or("Неизвестный Job ID")?;
        job.result.clone().ok_or_else(|| job.status.error.clone().unwrap_or("Снимок ещё не завершён".into()))
    }
    /// Move completed content into a recoverable in-memory workspace before
    /// another capture can replace the job. Idempotent if an IPC reply was lost.
    pub fn retain(&self,id:u64)->Result<(),String>{
        let mut inner=self.inner.lock().map_err(|e|e.to_string())?;
        if inner.retained.contains_key(&id){return Ok(());}
        if inner.retained.len()>=24{return Err("Лимит несохранённых снимков".into());}
        let job=inner.job.as_mut().filter(|j|j.status.job_id==id&&!j.claimed).ok_or("Неизвестный Job ID")?;
        let content=job.result.clone().ok_or("Снимок ещё не завершён")?;
        job.claimed=true;
        inner.retained.insert(id,content);
        Ok(())
    }
    pub fn release(&self,id:u64)->Result<(),String>{
        self.inner.lock().map_err(|e|e.to_string())?.retained.remove(&id);
        Ok(())
    }
    pub fn pending(&self)->Result<PendingJobs,String>{
        let inner=self.inner.lock().map_err(|e|e.to_string())?;
        Ok(PendingJobs{current:inner.job.as_ref().filter(|j|j.status.phase.active()||(j.result.is_some()&&!j.claimed)).map(|j|j.status.clone()),
            retained:inner.retained.keys().copied().collect()})
    }
    pub fn close_blocked(&self)->bool{
        self.pending().map(|p|p.current.is_some()||!p.retained.is_empty()).unwrap_or(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::{Snapshot, Reading};
    use std::time::Duration;
    fn simulator() -> (Arc<Mutex<DriveSession>>, u64) {
        let mut actor = DriveSession::default();
        let st = actor.connect_or_configure(true, "SIM".into(), 9600, "8N1".into(), 1, 400).unwrap();
        actor.sim_regs.insert(0x0014, 150);
        actor.sim_regs.insert(0x0015, 380);
        actor.sim_regs.insert(0x0016, 320);
        actor.sim_regs.insert(0x0F08, 1);
        actor.sim_regs.insert(0x3000, 40000);
        (Arc::new(Mutex::new(actor)), st.session_id)
    }
    fn wait(manager: &JobManager, id: u64) -> JobStatus {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            let status = manager.status(id).unwrap();
            if !status.phase.active() { return status; }
            assert!(Instant::now() < end, "snapshot worker deadline");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    #[test]
    fn simulator_job_is_read_only_and_context_aware() {
        let (drive, session) = simulator();
        let before = drive.lock().unwrap().tx_count;
        let manager = JobManager::default();
        let id = manager.start(drive.clone(), session, "test".into(),
            ["U00".into()].into_iter().collect(), None).unwrap();
        let status = wait(&manager, id);
        assert_eq!(status.phase, Phase::Completed, "{:?}", status.error);
        assert_eq!(status.total, status.succeeded);
        let snap = Snapshot::from_json(&manager.result(id).unwrap()).unwrap();
        let row = snap.rows().iter().find(|r| r.code() == "U00.00").unwrap();
        assert!(matches!(row.reading(), Reading::Ok { decoded: 40000, .. }));
        let actor = drive.lock().unwrap();
        assert_eq!(actor.tx_count-before, status.total as u64);
        assert!(actor.guard.read_only);
        assert!(actor.require_snapshot_idle().is_ok());
    }
    #[test]
    fn complete_catalog_simulator_has_614_requests() {
        let (drive, session) = simulator();
        let before = drive.lock().unwrap().tx_count;
        let groups = drive.lock().unwrap().parameters.iter().map(|p| p.group.clone()).collect();
        let manager = JobManager::default();
        let id = manager.start(drive.clone(), session, "all".into(), groups, None).unwrap();
        let status = wait(&manager, id);
        assert_eq!(status.phase, Phase::Completed, "{:?}", status.error);
        assert_eq!((status.total, status.attempted, status.succeeded, status.failed), (614, 614, 614, 0));
        assert_eq!(drive.lock().unwrap().tx_count-before, 614);
        let snap = Snapshot::from_json(&manager.result(id).unwrap()).unwrap();
        assert_eq!(snap.rows().len(), 617);
        for code in ["F00.00", "F00.19", "F00.24"] {
            assert_eq!(snap.rows().iter().find(|r| r.code()==code).unwrap().reading(), &Reading::ExcludedSensitive);
        }
    }
    #[test]
    fn actor_lease_blocks_writes_and_monitor_without_frames() {
        let (drive, session) = simulator();
        let mut actor = drive.lock().unwrap();
        actor.begin_snapshot(session, 7).unwrap();
        let before = actor.tx_count;
        assert!(actor.write_register_safe_ex(0x0300, 1, None).is_err());
        assert!(actor.stage_eeprom_parameter("F03.00").is_err());
        assert!(actor.persist_eeprom_parameter("F03.00", 1).is_err());
        let tel = actor.poll_monitor_mode(crate::actor::MonitorReadMode::Block7, 50).unwrap();
        assert!(tel.snapshot_paused && tel.output_freq_hz.is_none());
        assert_eq!(actor.tx_count, before);
        actor.end_snapshot(session, 8);
        assert!(actor.require_snapshot_idle().is_err());
        actor.end_snapshot(session, 7);
        assert!(actor.require_snapshot_idle().is_ok());
    }
    #[test]
    fn deterministic_session_change_between_transactions_preserves_partial() {
        let (drive,session)=simulator();
        let manager=JobManager::default();let id=1;
        let builder=SnapshotBuilder::new("test".into(),"test".into(),None,Connection{
            origin:Origin::Simulator,transport:Transport::Simulator,endpoint:"sim".into(),unit_id:1,session_id:session},
            ["F15".into()].into_iter().collect(),Utc::now()).unwrap();
        let targets=builder.targets().map(|(c,a)|(c.to_owned(),a)).collect::<Vec<_>>();
        drive.lock().unwrap().begin_snapshot(session,id).unwrap();
        let cancel=Arc::new(AtomicBool::new(false));
        manager.inner.lock().unwrap().job=Some(Job{status:JobStatus{job_id:id,session_id:session,phase:Phase::Acquiring,
            total:targets.len(),attempted:0,succeeded:0,failed:0,current_code:None,elapsed_ms:0,completion:None,error:None},
            cancel:cancel.clone(),result:None,claimed:false});
        let before=drive.lock().unwrap().tx_count;
        let (completion,json)=manager.acquire(&drive,session,id,builder,targets,&cancel,Instant::now(),|n|{
            if n==1 {drive.lock().unwrap().disconnect();}
        }).unwrap();
        assert_eq!(completion,Completion::SessionChanged);
        assert_eq!(drive.lock().unwrap().tx_count,before+1);
        let s=Snapshot::from_json(&json).unwrap();assert_eq!(s.completion(),Completion::SessionChanged);
        assert_eq!(s.rows().iter().filter(|r|matches!(r.reading(),Reading::Ok{..})).count(),1);
    }
    #[test]
    fn stale_job_and_session_are_rejected() {
        let (drive, session) = simulator();
        let manager = JobManager::default();
        assert!(manager.start(drive.clone(), session+1, "test".into(), ["F15".into()].into_iter().collect(), None).is_err());
        assert!(manager.cancel(1).is_err());
        let id = manager.start(drive.clone(), session, "test".into(), ["F15".into()].into_iter().collect(), None).unwrap();
        let _ = wait(&manager, id);
        assert!(manager.close_blocked());
        assert!(manager.start(drive.clone(),session,"blocked".into(),["F15".into()].into_iter().collect(),None).is_err());
        manager.retain(id).unwrap();manager.retain(id).unwrap();
        assert_eq!(manager.pending().unwrap().retained,vec![id]);
        let id2 = manager.start(drive, session, "next".into(), ["F15".into()].into_iter().collect(), None).unwrap();
        assert_ne!(id, id2);
        assert!(manager.cancel(id).is_err());
        let _ = wait(&manager, id2);
        assert!(manager.result(id).is_ok());
        manager.retain(id2).unwrap();manager.release(id).unwrap();manager.release(id2).unwrap();
        assert!(!manager.close_blocked());
    }
}

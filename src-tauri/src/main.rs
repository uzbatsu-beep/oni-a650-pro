#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(all(feature = "gui", windows))]
mod file_dialog;

#[cfg(not(feature = "gui"))]
use a650_core::actor::DriveSession;

#[cfg(feature = "gui")]
mod gui_app {
    use a650_core::actor::{
        enumerate_ports, ConnectionStatusDto, EepromItem, EepromPreview, DriveSession, DriveTelemetryDto, EthernetProtocol, MonitorReadMode,
        RegisterExchangeResultDto, SerialPortInfoDto, SharedDriveState,
    };
    use a650_core::addresses::parameter_addresses;
    use a650_core::ods::{parse_studio_profile, serialize_studio_profile, StudioProfile};
    use std::sync::{Arc, Mutex};
    use a650_core::snapshot::acquisition::{JobManager, JobStatus, PendingJobs};
    use tauri::Manager;
    use a650_core::recorder::{self,Recorder,Header,Mode,Status,Page,Handle};
    use std::sync::atomic::{AtomicBool,Ordering};
    #[derive(Clone,Default)]
    struct RecorderRegistry { handle:Arc<Mutex<Option<Handle>>>, starting:Arc<AtomicBool> }
    struct StartGuard(Arc<AtomicBool>);
    impl Drop for StartGuard{fn drop(&mut self){self.0.store(false,Ordering::Release);}}
    use a650_core::snapshot::{Snapshot, comparison::{self, Input, Report, SourceInfo}};
    use std::collections::BTreeSet;

    #[tauri::command]
    pub fn list_serial_ports() -> Vec<SerialPortInfoDto> {
        enumerate_ports()
    }

    #[tauri::command]
    pub fn get_connection_status(
        state: tauri::State<'_, SharedDriveState>,
        session_id: u64,
    ) -> Result<ConnectionStatusDto, String> {
        let sess = state.0.lock().map_err(|e| e.to_string())?;
        sess.require_session(session_id)?;
        Ok(sess.status_dto())
    }

    #[tauri::command]
    pub fn connect_serial(
        state: tauri::State<'_, SharedDriveState>,
        simulated: bool,
        port_name: String,
        baud_rate: u32,
        frame_format: String,
        slave_id: u8,
        timeout_ms: Option<u64>,
    ) -> Result<ConnectionStatusDto, String> {
        let mut sess = state.0.lock().map_err(|e| e.to_string())?;
        sess.connect_or_configure(
            simulated,
            port_name,
            baud_rate,
            frame_format,
            slave_id,
            timeout_ms.unwrap_or(400),
        )
    }

    #[tauri::command]
    pub async fn connect_ethernet(
        state: tauri::State<'_, SharedDriveState>, ip: String, port: u16, slave_id: u8, timeout_ms: Option<u64>,
        protocol: Option<EthernetProtocol>,
    ) -> Result<ConnectionStatusDto, String> {
        state.0.lock().map_err(|e| e.to_string())?
            .connect_ethernet_with_protocol(&ip, port, slave_id, timeout_ms.unwrap_or(500), protocol.unwrap_or_default())
    }

    #[tauri::command]
    pub fn disconnect_serial(
        state: tauri::State<'_, SharedDriveState>,
    ) -> Result<ConnectionStatusDto, String> {
        let mut sess = state.0.lock().map_err(|e| e.to_string())?;
        Ok(sess.disconnect())
    }

    #[tauri::command]
    pub fn auto_scan_drive(
        state: tauri::State<'_, SharedDriveState>,
        port_name: String,
        slave_id: u8,
    ) -> Result<ConnectionStatusDto, String> {
        let mut sess = state.0.lock().map_err(|e| e.to_string())?;
        sess.auto_scan_port(port_name, slave_id)
    }

    #[tauri::command]
    pub async fn poll_drive_telemetry(
        state: tauri::State<'_, SharedDriveState>,
        session_id: u64,
        grouped: Option<bool>,
        read_mode: Option<MonitorReadMode>,
        period_ms: Option<u64>,
    ) -> Result<DriveTelemetryDto, String> {
        let mut sess = state.0.lock().map_err(|e| e.to_string())?;
        sess.require_session(session_id)?;
        let mode = read_mode.unwrap_or_else(|| {
            if grouped == Some(true) { MonitorReadMode::Block7 } else { MonitorReadMode::Single }
        });
        sess.poll_monitor_mode(mode, period_ms.unwrap_or(350))
    }

    #[tauri::command]
    pub fn set_safety_allow_write(
        state: tauri::State<'_, SharedDriveState>,
        session_id: u64,
        allow_write: bool,
    ) -> Result<bool, String> {
        let mut sess = state.0.lock().map_err(|e| e.to_string())?;
        sess.require_session(session_id)?;
        if allow_write { sess.require_snapshot_idle()?; }
        // Operator unlock is only possible on an offline simulator or a verified
        // live connection; reconnect/disconnect revokes any prior permission.
        if allow_write && !sess.simulated && !sess.connected {
            sess.guard.read_only = true;
            sess.record_audit("set_safety_guard_denied",
                serde_json::json!({ "reason": "physical drive not connected" }));
            return Err("ПЧ не подключён: SafetyGuard остаётся в режиме «Только чтение»".to_string());
        }
        sess.guard.read_only = !allow_write;
        let simulated = sess.simulated;
        sess.record_audit(
            "set_safety_guard",
            serde_json::json!({ "allow_write": allow_write, "simulated": simulated }),
        );
        Ok(!sess.guard.read_only)
    }

    #[tauri::command]
    pub fn write_register_fc06(
        state: tauri::State<'_, SharedDriveState>,
        session_id: u64,
        address: u16,
        value: u16,
        stop_only_code: Option<String>,
    ) -> Result<RegisterExchangeResultDto, String> {
        let mut sess = state.0.lock().map_err(|e| e.to_string())?;
        sess.require_session(session_id)?;
        sess.write_register_safe_ex(address, value, stop_only_code.as_deref())
    }

    #[tauri::command]
    pub fn eeprom_preview(state: tauri::State<'_, SharedDriveState>, session_id: u64) -> Result<EepromPreview, String> {
        let sess = state.0.lock().map_err(|e| e.to_string())?;
        sess.require_session(session_id)?;
        Ok(sess.eeprom_preview())
    }

    #[tauri::command]
    pub async fn stage_eeprom_parameter(state: tauri::State<'_, SharedDriveState>, session_id: u64, code: String) -> Result<EepromItem, String> {
        let mut sess = state.0.lock().map_err(|e| e.to_string())?;
        sess.require_session(session_id)?;
        sess.stage_eeprom_parameter(&code)
    }

    #[tauri::command]
    pub async fn persist_eeprom_parameter(state: tauri::State<'_, SharedDriveState>, session_id: u64, code: String, expected_raw: u16) -> Result<RegisterExchangeResultDto, String> {
        let mut sess = state.0.lock().map_err(|e| e.to_string())?;
        sess.require_session(session_id)?;
        sess.persist_eeprom_parameter(&code, expected_raw)
    }

    #[tauri::command]
    pub fn read_registers_fc03(
        state: tauri::State<'_, SharedDriveState>,
        session_id: u64,
        address: u16,
        count: u16,
    ) -> Result<RegisterExchangeResultDto, String> {
        let mut sess = state.0.lock().map_err(|e| e.to_string())?;
        sess.require_session(session_id)?;
        sess.require_snapshot_idle()?;
        sess.read_registers_ex(address, count)
    }

    #[tauri::command]
    pub fn calc_parameter_addresses(code: String) -> Result<(u16, Option<u16>), String> {
        let addrs = parameter_addresses(&code).map_err(|e| e.to_string())?;
        Ok((addrs.ram, addrs.eeprom))
    }

    #[tauri::command]
    pub async fn save_export_file(window: tauri::Window, format: String, content: String) -> Result<Option<String>, String> {
        #[cfg(windows)]
        {
            let owner = window.hwnd().map_err(|e| e.to_string())?.0 as isize;
            tauri::async_runtime::spawn_blocking(move || crate::file_dialog::save(owner, &format, &content))
                .await.map_err(|e| e.to_string())?
        }
        #[cfg(not(windows))]
        {
            let _ = (window, format, content);
            Err("Системный диалог доступен в сборке для Windows.".into())
        }
    }

    #[tauri::command]
    pub fn import_ods_text(content: String) -> Result<StudioProfile, String> {
        parse_studio_profile(&content, Some("ПЧ ONI A650M")).map_err(|e| e.to_string())
    }

    #[tauri::command]
    pub fn export_ods_text(profile: StudioProfile) -> String {
        serialize_studio_profile(&profile)
    }

    #[tauri::command]
    pub async fn snapshot_start(state: tauri::State<'_, SharedDriveState>, jobs: tauri::State<'_, JobManager>,
        session_id: u64, name: String, groups: BTreeSet<String>, firmware: Option<String>) -> Result<u64, String> {
        let drive = Arc::clone(&state.0);
        let manager = jobs.inner().clone();
        tauri::async_runtime::spawn_blocking(move || manager.start(drive, session_id, name, groups, firmware))
            .await.map_err(|e| e.to_string())?
    }
    #[tauri::command]
    pub fn snapshot_status(jobs: tauri::State<'_, JobManager>, job_id: u64) -> Result<JobStatus, String> {
        jobs.status(job_id)
    }
    #[tauri::command]
    pub fn snapshot_cancel(jobs: tauri::State<'_, JobManager>, job_id: u64) -> Result<(), String> {
        jobs.cancel(job_id)
    }
    #[tauri::command]
    pub fn snapshot_result(jobs: tauri::State<'_, JobManager>, job_id: u64) -> Result<String, String> {
        jobs.result(job_id)
    }

    #[tauri::command]
    pub fn snapshot_info(content:String)->Result<SourceInfo,String>{
        comparison::snapshot_info(&content).map_err(|e|e.to_string())
    }
    #[tauri::command]
    pub fn snapshot_compare(a:Input,b:Input,include_measurements:bool)->Result<Report,String>{
        comparison::compare(a,b,include_measurements).map_err(|e|e.to_string())
    }
    #[tauri::command]
    pub async fn snapshot_open_file(window:tauri::Window,format:String,directory:Option<String>)->Result<Option<serde_json::Value>,String>{
        #[cfg(windows)]{
            let owner=window.hwnd().map_err(|e|e.to_string())?.0 as isize;
            tauri::async_runtime::spawn_blocking(move ||{
                let Some(file)=crate::file_dialog::open(owner,&format,directory.as_deref())? else {return Ok(None)};
                if format=="snapshot"{Snapshot::from_json(&file.content).map_err(|e|e.to_string())?;}
                else {parse_studio_profile(&file.content,Some("ПЧ ONI A650M")).map_err(|e|e.to_string())?;}
                serde_json::to_value(file).map(Some).map_err(|e|e.to_string())
            }).await.map_err(|e|e.to_string())?
        }
        #[cfg(not(windows))]{let _=(window,format,directory);Err("Требуется Windows".into())}
    }
    #[tauri::command]
    pub async fn snapshot_save_file(window:tauri::Window,content:String,directory:Option<String>)->Result<Option<String>,String>{
        let content=Snapshot::from_json(&content).and_then(|s|s.to_json()).map_err(|e|e.to_string())?;
        #[cfg(windows)]{
            let owner=window.hwnd().map_err(|e|e.to_string())?.0 as isize;
            tauri::async_runtime::spawn_blocking(move ||crate::file_dialog::save_in(owner,"snapshot",&content,directory.as_deref()))
                .await.map_err(|e|e.to_string())?
        }
        #[cfg(not(windows))]{let _=(window,content,directory);Err("Требуется Windows".into())}
    }
    #[tauri::command]
    pub async fn snapshot_export_comparison(window:tauri::Window,a:Input,b:Input,include_measurements:bool,
        codes:Option<BTreeSet<String>>,directory:Option<String>)->Result<Option<String>,String>{
        let report=comparison::compare(a,b,include_measurements).map_err(|e|e.to_string())?;
        let csv=comparison::report_csv(&report,codes).map_err(|e|e.to_string())?;
        #[cfg(windows)]{
            let owner=window.hwnd().map_err(|e|e.to_string())?.0 as isize;
            tauri::async_runtime::spawn_blocking(move ||crate::file_dialog::save_in(owner,"comparison_csv",&csv,directory.as_deref()))
                .await.map_err(|e|e.to_string())?
        }
        #[cfg(not(windows))]{let _=(window,csv,directory);Err("Требуется Windows".into())}
    }
    #[tauri::command]
    pub fn snapshot_pending(jobs:tauri::State<'_,JobManager>)->Result<PendingJobs,String>{jobs.pending()}
    #[tauri::command]
    pub fn snapshot_retain(jobs:tauri::State<'_,JobManager>,job_id:u64)->Result<(),String>{jobs.retain(job_id)}
    #[tauri::command]
    pub fn snapshot_release(jobs:tauri::State<'_,JobManager>,job_id:u64)->Result<(),String>{jobs.release(job_id)}
    #[tauri::command]
    pub async fn recorder_start(window:tauri::Window,state:tauri::State<'_,SharedDriveState>,registry:tauri::State<'_,RecorderRegistry>,session_id:u64,
        name:String,mode:Mode,directory:Option<String>)->Result<Option<Status>,String>{
        #[cfg(windows)]{
            let owner=window.hwnd().map_err(|e|e.to_string())?.0 as isize;let drive=Arc::clone(&state.0);
            let registry=registry.inner().clone();
            if registry.starting.swap(true,Ordering::AcqRel){return Err("Диалог записи уже открыт".into());}
            let guard=StartGuard(registry.starting.clone());
            tauri::async_runtime::spawn_blocking(move||{
                let _guard=guard;
                let header={
                    let actor=drive.lock().map_err(|e|e.to_string())?;
                    actor.require_session(session_id)?;
                    if !actor.simulated&&!actor.connected{return Err("Подключите ПЧ".into());}
                    if actor.recorder_handle().is_some_and(|h|h.active()){return Err("Запись уже выполняется".into());}
                    let st=actor.status_dto();let transport=if st.simulated{"simulator"}else if st.ethernet_endpoint.is_some(){
                        if st.ethernet_protocol==Some(EthernetProtocol::ModbusTcp){"modbus_tcp"}else{"rtu_over_tcp"}
                    }else{"serial_rtu"};
                    Header{recording_id:format!("{}-{}",chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default(),session_id),
                        session_id,model:"A650M".into(),origin:if st.simulated{"simulator"}else{"physical"}.into(),transport:transport.into(),
                        endpoint:if st.simulated{"simulator".into()}else{format!("{} · {} · {}",st.port_name,st.baud_rate,st.frame_format)},unit_id:st.slave_id,mode,name}
                };
                let Some(path)=crate::file_dialog::choose_save(owner,"recording",directory.as_deref())?else{return Ok(None)};
                let rec=Recorder::start(&path,header)?;let handle=rec.handle();
                drive.lock().map_err(|e|e.to_string())?.attach_recorder(session_id,rec)?;
                *registry.handle.lock().map_err(|e|e.to_string())?=Some(handle.clone());
                handle.status().map(Some)
            }).await.map_err(|e|e.to_string())?
        }
        #[cfg(not(windows))]{let _=(window,state,registry,session_id,name,mode,directory);Err("Требуется Windows".into())}
    }
    #[tauri::command]
    fn recorder_status(registry:tauri::State<'_,RecorderRegistry>)->Result<Option<Status>,String>{
        let handle=registry.handle.lock().map_err(|e|e.to_string())?.clone();
        handle.map(|h|h.status()).transpose()
    }
    #[tauri::command]
    pub async fn recorder_stop(state:tauri::State<'_,SharedDriveState>,recording_id:String)->Result<(),String>{
        let drive=Arc::clone(&state.0);
        tauri::async_runtime::spawn_blocking(move||drive.lock().map_err(|e|e.to_string())?.stop_recorder(&recording_id)).await.map_err(|e|e.to_string())?
    }
    #[tauri::command]
    pub async fn recorder_marker(state:tauri::State<'_,SharedDriveState>,recording_id:String,text:String)->Result<(),String>{
        let drive=Arc::clone(&state.0);
        tauri::async_runtime::spawn_blocking(move||drive.lock().map_err(|e|e.to_string())?.recorder_marker(&recording_id,text)).await.map_err(|e|e.to_string())?
    }
    #[tauri::command]
    pub async fn recorder_open(window:tauri::Window,directory:Option<String>)->Result<Option<String>,String>{
        #[cfg(windows)]{let owner=window.hwnd().map_err(|e|e.to_string())?.0 as isize;
            tauri::async_runtime::spawn_blocking(move||crate::file_dialog::choose_open(owner,"recording",directory.as_deref())
                .map(|p|p.map(|p|p.display().to_string()))).await.map_err(|e|e.to_string())?
        }
        #[cfg(not(windows))]{let _=(window,directory);Err("Требуется Windows".into())}
    }
    #[tauri::command]
    pub async fn recorder_page(path:String,kind:String,offset:u64)->Result<Page,String>{
        tauri::async_runtime::spawn_blocking(move||recorder::page(std::path::Path::new(&path),&kind,offset)).await.map_err(|e|e.to_string())?
    }
    #[tauri::command]
    pub async fn recorder_export(window:tauri::Window,path:String,kind:String,directory:Option<String>)->Result<Option<String>,String>{
        #[cfg(windows)]{let owner=window.hwnd().map_err(|e|e.to_string())?.0 as isize;
            tauri::async_runtime::spawn_blocking(move||{
                use std::io::Write;
                let Some(dest)=crate::file_dialog::choose_save(owner,"recording_csv",directory.as_deref())?else{return Ok(None)};
                let mut temp=tempfile::NamedTempFile::new_in(dest.parent().ok_or("Нет папки")?).map_err(|e|e.to_string())?;
                temp.write_all(b"\xef\xbb\xbf").map_err(|e|e.to_string())?;
                recorder::export_csv(std::path::Path::new(&path),&kind,&mut temp)?;
                temp.as_file().sync_all().map_err(|e|e.to_string())?;
                temp.persist(&dest).map_err(|e|e.to_string())?;Ok(Some(dest.display().to_string()))
            }).await.map_err(|e|e.to_string())?
        }
        #[cfg(not(windows))]{let _=(window,path,kind,directory);Err("Требуется Windows".into())}
    }
    pub fn run() {
        tauri::Builder::default()
            .manage(SharedDriveState(Arc::new(Mutex::new(DriveSession::default()))))
            .manage(JobManager::default())
            .manage(RecorderRegistry::default())
            .on_window_event(|window,event| {
                if let tauri::WindowEvent::CloseRequested { api,.. }=event {
                    let registry=window.state::<RecorderRegistry>();
                    let recorder_active=registry.starting.load(Ordering::Acquire)||registry.handle.lock().map(|h|h.as_ref().is_some_and(|h|h.active())).unwrap_or(true);
                    if window.state::<JobManager>().close_blocked()||recorder_active{
                        api.prevent_close();
                        #[cfg(windows)]
                        if let Ok(hwnd)=window.hwnd(){
                            use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW,MB_OK,MB_ICONWARNING};
                            let title:Vec<u16>="ONI A650M PRO".encode_utf16().chain(Some(0)).collect();
                            let message:Vec<u16>="Чтение или запись сеанса выполняется либо есть несохранённые снимки. Завершите запись в «Диагностике» и сохраните или закройте снимки.".encode_utf16().chain(Some(0)).collect();
                            unsafe { MessageBoxW(hwnd.0 as _,message.as_ptr(),title.as_ptr(),MB_OK|MB_ICONWARNING); }
                        }
                    }
                }
            })
            .invoke_handler(tauri::generate_handler![
                list_serial_ports,
                get_connection_status,
                connect_serial,
                connect_ethernet,
                disconnect_serial,
                auto_scan_drive,
                poll_drive_telemetry,
                set_safety_allow_write,
                write_register_fc06,
                eeprom_preview,
                stage_eeprom_parameter,
                persist_eeprom_parameter,
                read_registers_fc03,
                snapshot_start, snapshot_status, snapshot_cancel, snapshot_result,
                snapshot_info, snapshot_compare, snapshot_open_file, snapshot_save_file, snapshot_export_comparison,
                snapshot_pending, snapshot_retain, snapshot_release,
                recorder_start, recorder_status, recorder_stop, recorder_marker, recorder_open, recorder_page, recorder_export,
                calc_parameter_addresses,
                save_export_file,
                import_ods_text,
                export_ods_text,
            ])
            .run(tauri::generate_context!())
            .expect("error while running ONI A650 PRO Tauri application");
    }
}

#[cfg(feature = "gui")]
fn main() {
    gui_app::run();
}

#[cfg(not(feature = "gui"))]
fn main() {
    let sess = DriveSession::default();
    let ports = a650_core::actor::enumerate_ports();
    println!(
        "ONI A650 PRO Rust Core initialized: {} parameters, {} fault codes loaded.",
        sess.parameters.len(),
        sess.faults.len()
    );
    if ports.is_empty() {
        println!("Available COM ports: none detected.");
    } else {
        println!("Available COM ports:");
        for p in ports {
            println!("  - {} ({})", p.name, p.description);
        }
    }
}

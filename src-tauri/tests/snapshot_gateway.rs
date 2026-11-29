//! Local gateway protocol fixtures: no actual drive is involved.
use a650_core::actor::{DriveSession, EthernetProtocol};
use a650_core::modbus::crc16_modbus;
use a650_core::snapshot::{Completion, ReadFailure, Reading, Snapshot};
use a650_core::snapshot::acquisition::{JobManager, Phase, JobStatus};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

fn gateway(run: impl FnOnce(TcpStream) + Send + 'static) -> (u16, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let worker = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream.set_nodelay(true).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
        run(stream);
    });
    (port, worker)
}
fn mbap_request(s: &mut TcpStream, tid: u16, address: u16) {
    let mut buf = [0u8;12];
    s.read_exact(&mut buf).unwrap();
    let [th,tl] = tid.to_be_bytes();
    let [ah,al] = address.to_be_bytes();
    assert_eq!(buf, [th,tl,0,0,0,6,1,3,ah,al,0,1]);
}
fn mbap_reply(s: &mut TcpStream, tid: u16, body: &[u8]) {
    let [th,tl] = tid.to_be_bytes();
    s.write_all(&[th,tl,0,0,0,body.len() as u8]).unwrap();
    s.write_all(body).unwrap();
}
fn rtu_request(s: &mut TcpStream, address: u16) {
    let mut buf = [0u8;8];
    s.read_exact(&mut buf).unwrap();
    let [ah,al] = address.to_be_bytes();
    assert_eq!(buf[..6], [1,3,ah,al,0,1]);
    assert_eq!(buf[6..], crc16_modbus(&buf[..6]).to_le_bytes());
}
fn rtu_reply(s: &mut TcpStream, raw: u16) {
    let [hi,lo] = raw.to_be_bytes();
    let mut frame = vec![1,3,2,hi,lo];
    frame.extend_from_slice(&crc16_modbus(&frame).to_le_bytes());
    s.write_all(&frame).unwrap();
}
fn connected(port: u16, protocol: EthernetProtocol, timeout: u64) -> (Arc<Mutex<DriveSession>>, u64) {
    let mut drive = DriveSession::default();
    let status = drive.connect_ethernet_with_protocol("127.0.0.1",port,1,timeout,protocol).unwrap();
    (Arc::new(Mutex::new(drive)), status.session_id)
}
fn wait(manager: &JobManager, id: u64) -> JobStatus {
    let deadline = Instant::now()+Duration::from_secs(10);
    loop {
        let s=manager.status(id).unwrap();
        if !matches!(s.phase, Phase::Acquiring | Phase::Finalizing) { return s; }
        assert!(Instant::now()<deadline, "job timed out");
        thread::sleep(Duration::from_millis(5));
    }
}
fn reading<'a>(snap: &'a Snapshot, code: &str) -> &'a Reading {
    snap.rows().iter().find(|r|r.code()==code).unwrap().reading()
}
#[test]
fn mbap_exception_continues_then_invalid_header_stops_without_retry() {
    let (port, server) = gateway(|mut s| {
        mbap_request(&mut s,1,0x3000); mbap_reply(&mut s,1,&[1,3,2,0,0]);
        mbap_request(&mut s,2,0x0014); mbap_reply(&mut s,2,&[1,3,2,0,150]);
        mbap_request(&mut s,3,0x0015); mbap_reply(&mut s,3,&[1,0x83,2]);
        mbap_request(&mut s,4,0x0016); mbap_reply(&mut s,4,&[1,3,2,1,64]);
        mbap_request(&mut s,5,0x0F08);
        // Send the malformed header and its body in one write. The client rejects
        // the header without consuming the body, so Windows may report TCP RST
        // instead of EOF when it drops the socket. Neither permits a retry.
        s.write_all(&[0,99,0,0,0,5,1,3,2,0,0]).unwrap();
        match s.read(&mut [0u8;1]) {
            Ok(0) => {},
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {},
            other => panic!("Expected EOF or connection reset, without retry bytes: {other:?}"),
        }
    });
    let (drive, session)=connected(port,EthernetProtocol::ModbusTcp,1000);
    let manager=JobManager::default();
    let id=manager.start(drive.clone(),session,"partial".into(),["U00".into()].into_iter().collect(),None).unwrap();
    let status=wait(&manager,id);
    assert_eq!(status.completion,Some(Completion::LinkLost),"{:?}",status.error);
    assert_eq!((status.attempted,status.succeeded,status.failed),(4,2,2));
    let snap=Snapshot::from_json(&manager.result(id).unwrap()).unwrap();
    assert!(matches!(reading(&snap,"F00.21"),Reading::Failed{failure:ReadFailure::ModbusException,exception:Some(2),..}));
    assert!(matches!(reading(&snap,"F15.08"),Reading::Failed{failure:ReadFailure::InvalidResponse,..}));
    assert_eq!(reading(&snap,"U00.00"),&Reading::NotRead);
    assert_eq!(drive.lock().unwrap().tx_count,5);
    server.join().unwrap();
}
#[test]
fn mbap_timeout_is_typed_and_does_not_reopen() {
    let (port,server)=gateway(|mut s|{
        mbap_request(&mut s,1,0x3000); mbap_reply(&mut s,1,&[1,3,2,0,0]);
        mbap_request(&mut s,2,0x0014);
        thread::sleep(Duration::from_millis(600));
        assert_eq!(s.read(&mut [0u8;1]).unwrap(),0);
    });
    let (drive,session)=connected(port,EthernetProtocol::ModbusTcp,200);
    let manager=JobManager::default();
    let id=manager.start(drive.clone(),session,"timeout".into(),["F15".into()].into_iter().collect(),None).unwrap();
    let status=wait(&manager,id);
    assert_eq!(status.completion,Some(Completion::LinkLost),"{:?}",status.error);
    assert_eq!(status.attempted,1);
    let snap=Snapshot::from_json(&manager.result(id).unwrap()).unwrap();
    assert!(matches!(reading(&snap,"F00.20"),Reading::Failed{failure:ReadFailure::Timeout,..}));
    assert_eq!(reading(&snap,"F00.21"),&Reading::NotRead);
    assert_eq!(drive.lock().unwrap().tx_count,2);
    server.join().unwrap();
}
#[test]
fn rtu_over_tcp_cancel_is_between_requests_and_second_start_is_rejected() {
    let (started_tx,started_rx)=mpsc::channel();
    let (release_tx,release_rx)=mpsc::channel();
    let (port,server)=gateway(move |mut s|{
        rtu_request(&mut s,0x3000); rtu_reply(&mut s,0);
        rtu_request(&mut s,0x0014);
        started_tx.send(()).unwrap();
        release_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        rtu_reply(&mut s,150);
        assert_eq!(s.read(&mut [0u8;1]).unwrap(),0);
    });
    let (drive,session)=connected(port,EthernetProtocol::RtuOverTcp,2000);
    let manager=JobManager::default();
    let id=manager.start(drive.clone(),session,"cancel".into(),["F15".into()].into_iter().collect(),None).unwrap();
    started_rx.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(manager.start(drive.clone(),session,"duplicate".into(),["F15".into()].into_iter().collect(),None).is_err());
    manager.cancel(id).unwrap();
    release_tx.send(()).unwrap();
    let status=wait(&manager,id);
    assert_eq!(status.completion,Some(Completion::Cancelled),"{:?}",status.error);
    assert_eq!((status.attempted,status.succeeded),(1,1));
    let snap=Snapshot::from_json(&manager.result(id).unwrap()).unwrap();
    assert!(matches!(reading(&snap,"F00.20"),Reading::Ok{raw:150,..}));
    assert_eq!(reading(&snap,"F00.21"),&Reading::Cancelled);
    assert_eq!(drive.lock().unwrap().tx_count,2);
    drive.lock().unwrap().disconnect();
    assert!(manager.result(id).is_ok());
    server.join().unwrap();
}

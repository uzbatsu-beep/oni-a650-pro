//! Exact MBAP fixture: recorder on/off is observational, never an additional request.
use a650_core::{actor::{DriveSession,EthernetProtocol},recorder::{self,Recorder,Header,Mode,Handle,Status,Reason}};
use std::{io::{Read,Write},net::{TcpListener,TcpStream},thread,time::{Duration,Instant}};
fn req(s:&mut TcpStream,tid:u16,address:u16,count:u16){
    let mut b=[0;12];s.read_exact(&mut b).unwrap();let [th,tl]=tid.to_be_bytes();let [ah,al]=address.to_be_bytes();let [ch,cl]=count.to_be_bytes();
    assert_eq!(b,[th,tl,0,0,0,6,1,3,ah,al,ch,cl]);
}
fn reply(s:&mut TcpStream,tid:u16,body:&[u8]){let [h,l]=tid.to_be_bytes();let mut b=vec![h,l,0,0,0,body.len() as u8];b.extend(body);s.write_all(&b).unwrap();}
fn wait(h:&Handle)->Status{let end=Instant::now()+Duration::from_secs(5);loop{let s=h.status().unwrap();if !h.active(){return s;}assert!(Instant::now()<end);thread::sleep(Duration::from_millis(10));}}
#[test]
fn passive_exact_wire_and_session_boundary(){
    let listener=TcpListener::bind("127.0.0.1:0").unwrap();let port=listener.local_addr().unwrap().port();
    let server=thread::spawn(move||{let(mut s,_)=listener.accept().unwrap();s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        req(&mut s,1,0x3000,1);reply(&mut s,1,&[1,3,2,0,0]);
        req(&mut s,2,0x0f08,1);reply(&mut s,2,&[1,3,2,0,0]);
        req(&mut s,3,0x3000,1);reply(&mut s,3,&[1,3,2,0xec,0x78]);
        req(&mut s,4,0x0012,2);reply(&mut s,4,&[1,3,4,0,1,0xd4,0x31]);
        req(&mut s,5,0x2102,1);reply(&mut s,5,&[1,0x83,2]);
        req(&mut s,6,0x2102,1);reply(&mut s,6,&[1,3,2,0,18]);
        req(&mut s,7,0x2102,1);reply(&mut s,7,&[1,3,2,0,0]);
        assert_eq!(s.read(&mut [0u8;1]).unwrap(),0);
    });
    let mut d=DriveSession::default();let st=d.connect_ethernet_with_protocol("127.0.0.1",port,1,1000,EthernetProtocol::ModbusTcp).unwrap();
    let dir=tempfile::tempdir().unwrap();let path=dir.path().join("wire.odrec.jsonl");
    let r=Recorder::start(&path,Header{recording_id:"wire".into(),session_id:st.session_id,model:"A650M".into(),origin:"physical".into(),
        transport:"modbus_tcp".into(),endpoint:"loopback".into(),unit_id:1,mode:Mode::Full,name:"wire".into()}).unwrap();
    let h=r.handle();d.attach_recorder(st.session_id,r).unwrap();
    assert!(d.stop_recorder("old").is_err());assert!(d.recorder_marker("old","not allowed".into()).is_err());
    d.recorder_marker("wire","test".into()).unwrap();
    let before=d.tx_count;
    assert_eq!(d.read_registers_ex(0x0f08,1).unwrap().values,[0]);
    assert_eq!(d.read_registers_ex(0x3000,1).unwrap().values,[0xec78]);
    d.read_registers_ex(0x12,2).unwrap();
    assert!(d.read_registers_ex(0x2102,1).is_err());
    d.read_registers_ex(0x2102,1).unwrap();d.read_registers_ex(0x2102,1).unwrap();
    assert!(d.write_register_safe_ex(0x0301,150,None).is_err());assert_eq!(d.tx_count-before,6);
    d.disconnect();let status=wait(&h);assert_eq!(status.reason,Reason::SessionChanged);
    assert_eq!((status.stats.tx,status.stats.rx,status.stats.successful,status.stats.modbus_exception),(6,6,5,1));
    let p=recorder::page(&path,"all",0).unwrap();assert!(!p.incomplete);
    assert!(p.rows.iter().any(|v|v["type"]=="telemetry"&&v["data"]["value"]==-50.0));
    assert!(p.rows.iter().any(|v|v["data"]["name"]=="fault_cleared"));
    assert!(p.rows.iter().any(|v|v["data"]["name"]=="write_rejected_or_unverified"));
    assert!(!std::fs::read_to_string(&path).unwrap().contains("54321"));
    let mut csv=Vec::new();recorder::export_csv(&path,"telemetry",&mut csv).unwrap();
    assert!(String::from_utf8(csv).unwrap().contains("-50.0"));
    server.join().unwrap();
}

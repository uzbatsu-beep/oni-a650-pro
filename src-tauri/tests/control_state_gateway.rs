//! Exact-wire local fixture; never runs a real motor.
use a650_core::actor::{DriveSession,EthernetProtocol};
use std::{io::{Read,Write},net::{TcpListener,TcpStream},thread,time::Duration};
fn exchange(s:&mut TcpStream,id:u16,fc:u8,address:u16,argument:u16,reply:Option<u16>){
    let mut b=[0;12];s.read_exact(&mut b).unwrap();
    let [th,tl]=id.to_be_bytes();let [ah,al]=address.to_be_bytes();let [vh,vl]=argument.to_be_bytes();
    assert_eq!(b,[th,tl,0,0,0,6,1,fc,ah,al,vh,vl]);
    if fc==6 {s.write_all(&b).unwrap();return;}
    let response=if let Some(raw)=reply{let [rh,rl]=raw.to_be_bytes();vec![th,tl,0,0,0,5,1,3,2,rh,rl]}
        else{vec![th,tl,0,0,0,3,1,0x83,2]};
    s.write_all(&response).unwrap();
}
fn fixture(cmd:u16,address:u16,frequency:u16,status:u16,fault:u16,last_state:Option<u16>,allowed:bool){
    let l=TcpListener::bind("127.0.0.1:0").unwrap();let port=l.local_addr().unwrap().port();
    let server=thread::spawn(move||{let(mut s,_)=l.accept().unwrap();s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut id=1;
        exchange(&mut s,id,3,0x3000,1,Some(0));id+=1;
        if address==0x2001{exchange(&mut s,id,3,0x0108,1,Some(5000));id+=1;}
        for (reg,raw) in [(0x2100,Some(0)),(0x3000,Some(frequency)),(0x2101,Some(status)),(0x2102,Some(fault)),(0x2100,last_state)]{
            exchange(&mut s,id,3,reg,1,raw);id+=1;
        }
        if allowed{exchange(&mut s,id,6,address,cmd,None);}
        match s.read(&mut[0u8;1]){Ok(0)=>{},Err(e) if e.kind()==std::io::ErrorKind::ConnectionReset=>{},other=>panic!("Unexpected extra frame or no disconnect: {other:?}")}
    });
    let mut d=DriveSession::default();d.connect_ethernet_with_protocol("127.0.0.1",port,1,1000,EthernetProtocol::ModbusTcp).unwrap();
    d.guard.read_only=false;
    let result=d.write_register_safe_ex(address,cmd,None);
    assert_eq!(result.is_ok(),allowed,"{result:?}");
    if last_state!=Some(0){assert!(d.guard.read_only);}
    d.disconnect();server.join().unwrap();
}
#[test]fn state_zero_qualified_explicit_start_and_frequency(){
    fixture(1,0x2000,0,8,0,Some(0),true);
    fixture(2,0x2000,0,10,0,Some(0),true);
    fixture(1300,0x2001,0,0,0,Some(0),true);
}
#[test]fn state_zero_rejects_nonzero_output_fault_wrong_source_and_changed_state(){
    fixture(1,0x2000,1,8,0,Some(0),false);
    fixture(1,0x2000,0,8,18,Some(0),false);
    fixture(1,0x2000,0,0,0,Some(0),false);
    fixture(1,0x2000,0,8,0,Some(1),false);
    fixture(1,0x2000,0,8,0,None,false);
}

/* Passive diagnostic workspace: Rust owns all captured data. */
(function(root){
'use strict';
class Workspace{
 constructor(invoke,active){
   this.invoke=invoke;this.active=active;this.$=id=>document.getElementById(id);this.status=null;this.path=null;this.offset=0;this.busy=false;this.directory='';
   try{this.directory=localStorage.getItem('oni.recorder.directory')||'';}catch(_){}
   for(const btn of document.querySelectorAll('[data-rec-tab]'))btn.onclick=()=>this.tab(btn.dataset.recTab);
   for(const [id,fn] of Object.entries({recStart:()=>this.start(),recStop:()=>this.invoke('recorder_stop',{recordingId:this.status.header.recording_id}),recMark:()=>this.mark(),recOpen:()=>this.open(),recLast:()=>this.view(this.status.path),recPrev:()=>this.page(Math.max(0,this.offset-250)),recNext:()=>this.page(this.offset+250),recExport:()=>this.export()}))
     this.$(id).onclick=()=>this.run(fn);
   this.$('recFilter').onchange=()=>this.run(()=>this.page(0));
   if(invoke)this.poll();else{this.notice('Требуется Windows-приложение');this.$('recStart').disabled=true;this.$('recOpen').disabled=true;}
 }
 notice(text){this.$('recNotice').textContent=text;}
 tab(name){for(const el of document.querySelectorAll('[data-rec-panel]'))el.classList.toggle('hidden',el.dataset.recPanel!==name);
   for(const b of document.querySelectorAll('[data-rec-tab]')){b.classList.toggle('pro-btn-primary',b.dataset.recTab===name);b.classList.toggle('pro-btn-outline',b.dataset.recTab!==name);}}
 async run(fn){if(this.busy||!this.invoke)return;this.busy=true;try{await fn();}catch(e){this.notice(String(e));}finally{this.busy=false;}}
 remember(path){this.directory=path.slice(0,Math.max(path.lastIndexOf('/'),path.lastIndexOf('\\'))+1);try{localStorage.setItem('oni.recorder.directory',this.directory);}catch(_){}}
 async start(){const active=this.active();if(!active)throw Error('Подключите ПЧ или симулятор');
   const name=this.$('recName').value.trim();if(!name)throw Error('Укажите имя');
   const result=await this.invoke('recorder_start',{sessionId:active.session_id,name,mode:this.$('recMode').value,directory:this.directory||null});
   if(result){this.status=result;this.remember(result.path);this.notice('Запись: '+result.path);this.render();}}
 async mark(){await this.invoke('recorder_marker',{recordingId:this.status.header.recording_id,text:this.$('recMarker').value});this.$('recMarker').value='';}
 async poll(){try{this.status=await this.invoke('recorder_status');this.render();}catch(e){this.notice('Статус регистратора: '+String(e));}
   finally{setTimeout(()=>this.poll(),250);}}
 render(){const s=this.status;const active=s&&['recording','finalizing'].includes(s.phase);
   this.$('recStart').disabled=!!active;this.$('recStop').disabled=!s||s.phase!=='recording';this.$('recMark').disabled=!s||s.phase!=='recording';
   this.$('recMode').disabled=!!active;this.$('recName').disabled=!!active;this.$('recLast').disabled=!s||!!active;
   this.$('recState').textContent=s?s.phase+' · '+s.reason+' · '+s.header.origin+' · '+s.header.transport+' · '+s.records+' строк · '+(s.bytes/1048576).toFixed(2)+' МиБ'+(s.error?' · '+s.error:''):'STOP';
   const q=s?.stats||{},fmt=v=>v==null?'—':(v/1000).toFixed(2)+' мс';
   const stats=[['Попытки',q.attempts],['TX',q.tx],['RX',q.rx],['Успешно',q.successful],['Ошибки',q.errors],['Timeout',q.timeout],['CRC',q.crc_error],['MBAP',q.mbap_error],['Exception',q.modbus_exception],['Не подтверждена запись',q.write_unknown],['Транспорт',q.transport_error],['Неверный ответ',q.invalid_response],['RTT min',fmt(q.rtt_min_us)],['RTT avg',fmt(q.rtt_avg_us)],['RTT P95 ≈',fmt(q.rtt_p95_us)],['RTT max',fmt(q.rtt_max_us)],['Интервал частоты',fmt(q.sample_interval_us)],['Потери очереди',s?.dropped],['Запись',s?.header.mode]];
   this.$('recStats').replaceChildren(...stats.map(([k,v])=>{const el=document.createElement('div');el.className='pro-card p-2';el.textContent=k+': '+(v??'—');return el;}));
   this.$('recRecent').replaceChildren(...(s?.recent||[]).slice().reverse().map(v=>{const el=document.createElement('p');el.className='text-xs mono break-all';el.textContent=v.ts+' · '+v.type+' · '+JSON.stringify(v.data);return el;}));}
 async open(){const path=await this.invoke('recorder_open',{directory:this.directory||null});if(path){this.remember(path);await this.view(path);}}
 async view(path){await this.page(0,path);}
 async page(offset,path=this.path){if(!path)return;
   this.$('recExport').disabled=true;
   const page=await this.invoke('recorder_page',{path,kind:this.$('recFilter').value,offset});
   this.path=path;this.offset=offset;this.$('recFileInfo').textContent=page.header.header.name+' · '+page.header.header.origin+' · '+(page.incomplete?'Незавершённый файл':page.footer.reason)+' · '+this.path;
   this.$('recPage').textContent=(page.total?offset+1:0)+'–'+(offset+page.rows.length)+' / '+page.total;
   this.$('recPrev').disabled=offset===0;this.$('recNext').disabled=offset+page.rows.length>=page.total;this.$('recExport').disabled=false;
   this.$('recRows').replaceChildren(...page.rows.map(v=>{const tr=document.createElement('tr');for(const text of [v.seq+' · '+v.ts,v.type,JSON.stringify(v.data)]){const td=document.createElement('td');td.className='p-2 break-all';td.textContent=text;tr.append(td);}return tr;}));}
 async export(){if(!this.path)return;const p=await this.invoke('recorder_export',{path:this.path,kind:this.$('recFilter').value,directory:this.directory||null});if(p){this.remember(p);this.notice('CSV сохранён: '+p);}}
}
root.RecorderWorkspace=Workspace;
})(window);

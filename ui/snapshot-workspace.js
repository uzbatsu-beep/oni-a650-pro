/* Read-only workspace. Source content is never applied to the parameter editor. */
(function(root){
  'use strict';
  const STATUS = {equal:'Совпадает',changed:'Отличается',missing_a:'Нет A',missing_b:'Нет B',missing_both:'Нет обоих',incompatible:'Несовместимо',not_applicable:'Неприменимо'};
  const TRANSFER = {read_only:'Только чтение',restricted:'Исключён',review_required:'Требует проверки'};
  const RATING = {equal:'совпадает',different:'различается',unknown:'не подтверждён'};
  const MAX=24;
  function filteredRows(rows,filter,query,group,includeRO){
    query=query.trim().toLocaleLowerCase('ru');
    return rows.filter(r=>(includeRO||r.access!=='R')&&(group==='ALL'||r.group===group)&&
      (filter==='all'||r.status===filter||(filter==='missing'&&r.status.startsWith('missing_')))&&
      (!query||(r.code+' '+r.name).toLocaleLowerCase('ru').includes(query)));
  }
  function directoryOf(path){const i=Math.max(path.lastIndexOf('\\'),path.lastIndexOf('/'));return i<0?'':path.slice(0,i+1);}
  function selectedPlan(catalog,groups){
    return catalog.filter(p=>!['F00.00','F00.19','F00.24'].includes(p.id)&&
      (groups.includes(p.g)||['F00.20','F00.21','F00.22'].includes(p.id)||(groups.includes('U00')&&p.id==='F15.08'))).length;
  }
  class Workspace {
    constructor(options){
      Object.assign(this,options);this.client=this.invoke?new SnapshotJobClient(this.invoke):null;
      this.items=new Map();this.seq=0;this.job=null;this.busy=false;this.tracking=false;this.dialogBusy=false;this.report=null;this.reportArgs=null;this.generation=0;
      this.$=id=>document.getElementById(id);
      this.groups=[...new Set(this.catalog.map(p=>p.g))].sort();
      this.directory='';try{this.directory=localStorage.getItem('oni.snapshot.directory')||'';}catch(_){}
      const groupBox=this.$('snapGroups');
      for(const group of this.groups){const label=document.createElement('label'),cb=document.createElement('input');
        cb.type='checkbox';cb.value=group;cb.checked=!group.startsWith('U');label.append(cb,' '+group);groupBox.append(label);
        cb.addEventListener('change',()=>this.plan());}
      for(const [id,pred] of [['snapAll',()=>true],['snapSettings',g=>!g.startsWith('U')],['snapNone',()=>false]]){
        this.$(id).onclick=()=>{groupBox.querySelectorAll('input').forEach(cb=>cb.checked=pred(cb.value));this.plan();};
      }
      this.$('snapGroupFilter').append(new Option('Все группы','ALL'));
      this.groups.forEach(g=>this.$('snapGroupFilter').append(new Option(g,g)));
      document.querySelectorAll('[data-snap-tab]').forEach(btn=>btn.onclick=()=>this.tab(btn.dataset.snapTab));
      this.$('snapStart').onclick=()=>this.run(()=>this.capture());
      this.$('snapCancel').onclick=()=>this.run(async()=>{if(this.job!==null)await this.client.cancel(this.job);});
      this.$('snapRecover').onclick=()=>this.run(()=>this.recover());
      this.$('snapOpen').onclick=()=>this.run(()=>this.open('snapshot'));
      this.$('snapOpenOds').onclick=()=>this.run(()=>this.open('ods'));
      this.$('snapCompare').onclick=()=>this.run(()=>this.compare());
      this.$('snapExportAll').onclick=()=>this.run(()=>this.export(false));
      this.$('snapExportFiltered').onclick=()=>this.run(()=>this.export(true));
      for(const id of ['snapSourceA','snapSourceB','snapMeasurements'])this.$(id).onchange=()=>this.invalidate();
      for(const id of ['snapFilter','snapSearch','snapGroupFilter','snapReadOnly'])this.$(id).addEventListener('input',()=>this.renderRows());
      window.addEventListener('beforeunload',event=>{if(this.busy||this.hasUnsaved()){event.preventDefault();event.returnValue='';}});
      this.plan();this.renderFiles();this.refreshSources();
      this.notice(this.client?'Подключите ПЧ для чтения. Сохранённые снимки можно сравнивать офлайн.':'Снимки доступны в Windows-приложении.');
      if(this.client)this.run(()=>this.recover());
    }
    async run(fn){try{await fn();}catch(e){this.notice(String(e));this.notify(String(e),'error');}}
    notice(s){this.$('snapNotice').textContent=s;}
    tab(name){document.querySelectorAll('[data-snap-panel]').forEach(el=>el.classList.toggle('hidden',el.dataset.snapPanel!==name));
      document.querySelectorAll('[data-snap-tab]').forEach(el=>{el.classList.toggle('pro-btn-primary',el.dataset.snapTab===name);el.classList.toggle('pro-btn-outline',el.dataset.snapTab!==name);});}
    selected(){return [...this.$('snapGroups').querySelectorAll('input:checked')].map(cb=>cb.value);}
    plan(){const groups=this.selected();this.$('snapPlan').textContent=groups.length?'Групп: '+groups.length+' · запросов FC03: '+selectedPlan(this.catalog,groups):'Выберите хотя бы одну группу.';}
    hasUnsaved(){return [...this.items.values()].some(x=>x.dirty);}
    native(){if(!this.client)throw Error('Требуется Windows-приложение.');}
    capacity(){if(this.items.size>=MAX)throw Error('Закройте один из открытых источников (лимит '+MAX+').');}
    remember(path){if(!path)return;this.directory=directoryOf(path);try{localStorage.setItem('oni.snapshot.directory',this.directory);}catch(_){}}
    async dialog(fn){if(this.dialogBusy)throw Error('Файловый диалог уже открыт.');this.dialogBusy=true;try{return await fn();}finally{this.dialogBusy=false;}}
    setBusy(value){const changed=this.busy!==value;this.busy=value;this.$('snapStart').disabled=value;this.$('snapCancel').disabled=!value||this.job===null;if(changed)this.onBusy(value);}
    async capture(){
      this.native();if(this.busy||this.dialogBusy)return;this.capacity();
      const session=this.active();if(!session)throw Error('Подтвердите подключение к ПЧ или симулятору.');
      if(this.batchActive())throw Error('Сначала завершите чтение параметров.');
      const groups=this.selected(),name=this.$('snapName').value.trim(),firmware=this.$('snapFirmware').value.trim()||null;
      if(!name||!groups.length)throw Error('Укажите имя и выберите группы.');
      if(this.hasUnsaved()&&!window.confirm('Есть несохранённые снимки. Они останутся в списке до закрытия приложения. Продолжить?'))return;
      this.setBusy(true);
      try{
        this.job=await this.client.start(session.session_id,name,groups,firmware);
        this.$('snapCancel').disabled=false;
        await this.track();
      }catch(e){
        // Do not abandon a possibly active or completed native job on IPC failure.
        this.notice('Состояние не подтверждено. Нажмите «Восстановить состояние». '+String(e));
        throw e;
      }
    }
    async recover(){
      this.native();if(this.tracking||this.dialogBusy)return;
      const pending=await this.invoke('snapshot_pending');
      for(const id of pending.retained){
        if(![...this.items.values()].some(x=>x.jobId===id)){
          const content=await this.client.result(id);await this.add('snapshot',content,null,true,id);
        }
      }
      if(!pending.current){this.job=null;this.setBusy(false);return;}
      this.job=pending.current.job_id;this.setBusy(true);this.$('snapCancel').disabled=false;await this.track();
    }
    async track(){
      if(this.tracking)return;
      this.tracking=true;
      try{
        for(;;){
          const status=await this.client.status(this.job);
          this.$('snapProgress').max=Math.max(1,status.total);this.$('snapProgress').value=status.attempted;
          this.$('snapStatus').textContent=status.phase+' · '+status.attempted+'/'+status.total+
            ' · OK '+status.succeeded+' · ошибок '+status.failed+' · '+(status.current_code||'')+' · '+Math.round(status.elapsed_ms/1000)+' с';
          if(!['acquiring','finalizing'].includes(status.phase)){
            if(status.phase==='failed'){this.job=null;this.setBusy(false);throw Error(status.error||'Ошибка получения снимка');}
            const id=this.job,content=await this.client.result(id);
            if(![...this.items.values()].some(x=>x.jobId===id))await this.add('snapshot',content,null,true,id);
            await this.invoke('snapshot_retain',{jobId:id});
            this.job=null;this.setBusy(false);
            this.notice('Снимок получен: '+status.completion+'. Сохраните его в файл.');this.tab('files');break;
          }
          await new Promise(resolve=>setTimeout(resolve,SnapshotJobClient.POLL_MS));
        }
      }finally{this.tracking=false;}
    }
    async add(kind,content,path,dirty,jobId=null){
      this.capacity();const info=kind==='snapshot'?await this.invoke('snapshot_info',{content}):null;
      const id='source-'+(++this.seq);this.items.set(id,{id,kind,content,path,dirty,jobId,info,name:info?.name||path?.split(/[\\/]/).pop()||'ODS'});
      this.renderFiles();this.refreshSources(id);return id;
    }
    async open(kind){
      this.native();if(this.busy)return;this.capacity();
      await this.dialog(async()=>{const file=await this.invoke('snapshot_open_file',{format:kind,directory:this.directory||null});
        if(file){await this.add(kind,file.content,file.path,false);this.remember(file.path);this.notice('Открыт '+file.path);}});
    }
    async save(id){this.native();if(this.busy)return;const item=this.items.get(id);if(!item||item.kind!=='snapshot')return;
      await this.dialog(async()=>{const path=await this.invoke('snapshot_save_file',{content:item.content,directory:this.directory||null});
        if(path){if(item.jobId!==null)await this.invoke('snapshot_release',{jobId:item.jobId});item.path=path;item.dirty=false;this.remember(path);this.renderFiles();this.refreshSources();this.notice('Сохранено '+path);}});
    }
    async remove(id){if(this.dialogBusy||this.busy)return;const item=this.items.get(id);if(!item)return;
      if(item.dirty&&!window.confirm('Закрыть несохранённый снимок без сохранения?'))return;
      if(item.jobId!==null)await this.invoke('snapshot_release',{jobId:item.jobId});
      this.items.delete(id);this.invalidate();this.renderFiles();this.refreshSources();
    }
    renderFiles(){
      const list=this.$('snapFiles');list.replaceChildren();
      if(!this.items.size){const p=document.createElement('p');p.textContent='Нет открытых снимков или ODS.';p.className='text-xs pro-text-muted';list.append(p);}
      for(const item of this.items.values()){
        const row=document.createElement('div');row.className='flex flex-wrap items-center gap-2 pro-card p-3';
        const text=document.createElement('div');text.className='flex-1 text-xs';
        const title=document.createElement('strong');title.textContent=item.name+(item.dirty?' · не сохранён':'');text.append(title);
        const detail=document.createElement('p');detail.className='pro-text-muted';detail.textContent=item.kind==='ods'?'ODS · только Parameter Set':
          [item.info.origin,item.info.completion,item.info.ended_at,item.info.ratings.map((n,i)=>n===null?'—':n+' '+['кВт','В','А'][i]).join(' / ')].join(' · ');
        text.append(detail);if(item.path){const path=document.createElement('p');path.textContent=item.path;text.append(path);}
        row.append(text);
        if(item.kind==='snapshot'){const save=document.createElement('button');save.type='button';save.className='pro-btn-outline px-3 py-1.5 text-xs';save.textContent='Сохранить…';save.onclick=()=>this.run(()=>this.save(item.id));row.append(save);}
        const close=document.createElement('button');close.type='button';close.className='pro-btn-outline px-3 py-1.5 text-xs';close.textContent='Закрыть';close.onclick=()=>this.run(()=>this.remove(item.id));row.append(close);list.append(row);
      }
    }
    refreshSources(prefer){
      const a=this.$('snapSourceA'),b=this.$('snapSourceB'),previous=[a.value,b.value];
      for(const sel of [a,b]){sel.replaceChildren(new Option('Выберите источник',''),new Option('Заводской каталог','factory'));
        for(const item of this.items.values())sel.append(new Option(item.name+' · '+(item.kind==='ods'?'ODS':item.info.origin),item.id));}
      a.value=prefer||previous[0];b.value=previous[1]||'factory';
      if(a.value!==previous[0]||b.value!==previous[1])this.invalidate();
    }
    input(id){if(id==='factory')return {kind:'factory'};const item=this.items.get(id);if(!item)throw Error('Выберите оба источника.');return {kind:item.kind,content:item.content};}
    invalidate(){this.generation++;this.report=null;this.reportArgs=null;this.$('snapCompatibility').replaceChildren();this.renderRows();}
    async compare(){
      this.native();const args={a:this.input(this.$('snapSourceA').value),b:this.input(this.$('snapSourceB').value),includeMeasurements:this.$('snapMeasurements').checked};
      this.invalidate();const token=this.generation;const report=await this.invoke('snapshot_compare',args);if(token!==this.generation)return;
      this.report=report;this.reportArgs=args;const c=this.$('snapCompatibility');
      const line=document.createElement('p');line.textContent='Мощность: '+RATING[report.power]+'; напряжение: '+RATING[report.voltage]+'; ток: '+RATING[report.current];c.append(line);
      for(const [label,src] of [['A',report.a],['B',report.b]]){
        const p=document.createElement('p');p.textContent=label+': '+src.name+' · '+src.ratings.map((n,i)=>n===null?'—':n+' '+['кВт','В','А'][i]).join(' / ')+(src.origin?' · '+src.origin:'');c.append(p);}
      const warning=document.createElement('p');warning.style.color=report.requires_warning?'var(--warning)':'var(--text-muted)';
      warning.textContent=report.requires_warning?'Совместимость номиналов не подтверждена. Проверьте двигатель, защиты и аппаратно-зависимые параметры.':'Номиналы совпадают; это не разрешение переноса или записи.';
      c.append(warning);this.renderRows();
    }
    visible(){return filteredRows(this.report?.rows||[],this.$('snapFilter').value,this.$('snapSearch').value,this.$('snapGroupFilter').value,this.$('snapReadOnly').checked);}
    renderRows(){
      const tbody=this.$('snapRows');tbody.replaceChildren();const rows=this.visible(),all=this.report?.rows||[];
      const counts=all.reduce((m,r)=>(m[r.status]=(m[r.status]||0)+1,m),{});
      this.$('snapCounts').textContent=this.report?'Всего '+all.length+' · совпадают '+(counts.equal||0)+' · различия '+(counts.changed||0)+' · нет данных '+(['missing_a','missing_b','missing_both'].reduce((n,k)=>n+(counts[k]||0),0))+' · несовместимо '+(counts.incompatible||0)+' · неприменимо '+(counts.not_applicable||0)+' · показано '+rows.length:'Выполните сравнение.';
      const format=(v,u)=>v.value===null?(v.raw===null?'—':'RAW '+v.raw)+' · '+v.quality:
        Number(v.value).toLocaleString('ru',{maximumFractionDigits:8})+(u&&!v.label?' '+u:'')+(v.label?' · '+v.label:'')+' · RAW '+v.raw+' · '+v.quality;
      for(const r of rows){const tr=document.createElement('tr');tr.style.borderTop='1px solid var(--border)';
        for(const value of [r.code+' · '+r.name,format(r.a,r.unit),format(r.b,r.unit),r.delta===null?'—':Number(r.delta).toLocaleString('ru',{maximumFractionDigits:8}),STATUS[r.status],r.access+' · '+TRANSFER[r.transfer]]){
          const td=document.createElement('td');td.className='p-2 text-left';td.textContent=value;tr.append(td);}
        if(r.status==='changed')tr.cells[4].style.color='var(--warning)';tbody.append(tr);}
      this.$('snapExportAll').disabled=!this.report;this.$('snapExportFiltered').disabled=!this.report||!rows.length;
    }
    async export(filtered){if(!this.reportArgs)return;const args={...this.reportArgs,codes:filtered?this.visible().map(r=>r.code):null,directory:this.directory||null};
      await this.dialog(async()=>{const path=await this.invoke('snapshot_export_comparison',args);if(path){this.remember(path);this.notice('Отчёт сохранён '+path);}});}
  }
  root.SnapshotWorkspace=Workspace;
  if(typeof module!=='undefined'&&module.exports)module.exports={filteredRows,directoryOf,selectedPlan};
})(typeof window!=='undefined'?window:globalThis);

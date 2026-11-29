const test=require('node:test'),assert=require('node:assert/strict');
const {filteredRows,directoryOf,selectedPlan}=require('../snapshot-workspace.js');
test('filter keeps zero/missing/status distinct and read-only visible on demand',()=>{
 const rows=[{code:'F00.20',name:'Мощность',group:'F00',access:'R',status:'changed'},{code:'F15.03',name:'Таймаут',group:'F15',access:'RW',status:'missing_b'},{code:'F15.04',name:'Задержка',group:'F15',access:'RW',status:'equal'}];
 assert.deepEqual(filteredRows(rows,'changed','','ALL',false),[]);
 assert.equal(filteredRows(rows,'changed','мощ','ALL',true).length,1);
 assert.equal(filteredRows(rows,'missing','','F15',true)[0].code,'F15.03');
 assert.equal(filteredRows(rows,'equal','','ALL',true)[0].code,'F15.04');
});
test('remember directory and plan excludes secrets and includes context once',()=>{
 assert.equal(directoryOf('C:\\test\\a.odsnap.json'),'C:\\test\\');
 const catalog=['F00.00','F00.20','F00.21','F00.22','F15.08','U00.00'].map(id=>({id,g:id.split('.')[0]}));
 assert.equal(selectedPlan(catalog,['U00']),5);assert.equal(selectedPlan(catalog,['F00','F15','U00']),5);
});

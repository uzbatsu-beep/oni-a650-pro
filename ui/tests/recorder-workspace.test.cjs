const test=require('node:test'),assert=require('node:assert/strict'),fs=require('node:fs'),vm=require('node:vm');
test('recorder JS compiles; start is explicit and stop/marker carry recording ID',()=>{
 const code=fs.readFileSync(require.resolve('../recorder-workspace.js'),'utf8');new vm.Script(code);
 assert.match(code,/recordingId:this.status.header.recording_id/);
 assert.match(code,/setTimeout\(\(\)=>this.poll\(\),250\)/);
 assert.doesNotMatch(code,/read_registers_fc03|poll_drive_telemetry|write_register_fc06/);
});

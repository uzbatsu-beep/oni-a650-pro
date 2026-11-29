const test = require('node:test');
const assert = require('node:assert/strict');
const SnapshotJobClient = require('../snapshot-job.js');
test('native snapshot client preserves job ID independently of connection', async () => {
  const calls = [];
  const client = new SnapshotJobClient(async (cmd, args) => { calls.push([cmd, args]); return 7; });
  const id = await client.start(3, 'test', ['F15']);
  await client.status(id); await client.cancel(id); await client.result(id);
  assert.deepEqual(calls, [
    ['snapshot_start', {sessionId: 3, name: 'test', groups: ['F15'], firmware: null}],
    ['snapshot_status', {jobId: 7}], ['snapshot_cancel', {jobId: 7}], ['snapshot_result', {jobId: 7}]
  ]);
  assert.equal(SnapshotJobClient.POLL_MS, 250);
});

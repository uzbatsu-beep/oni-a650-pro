// Native job client; D-stage UI will own the timer and render the status.
// Never route status/result via the active drive session: old partial results survive disconnect.
class SnapshotJobClient {
  constructor(invoke) { this.invoke = invoke; }
  start(sessionId, name, groups, firmware = null) { return this.invoke('snapshot_start', { sessionId, name, groups, firmware }); }
  status(jobId) { return this.invoke('snapshot_status', { jobId }); }
  cancel(jobId) { return this.invoke('snapshot_cancel', { jobId }); }
  result(jobId) { return this.invoke('snapshot_result', { jobId }); }
}
SnapshotJobClient.POLL_MS = 250;
if (typeof module !== 'undefined' && module.exports) module.exports = SnapshotJobClient;

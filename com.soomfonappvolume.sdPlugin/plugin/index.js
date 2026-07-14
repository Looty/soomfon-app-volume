const { Plugins, Actions, log } = require('./utils/plugin');
const volumeServer = require('./volumeServer');

// Rotate ticks are coalesced per-context, but the coalescing now serves a
// different purpose than it used to. It used to exist to hide the cost of
// an expensive call (~480ms, spawning+Add-Type-compiling powershell.exe
// per call); now that calls go to an already-warm persistent process (see
// volumeServer.js) that cost is gone, but PowerShell still only processes
// one command at a time (a single ReadLine loop), so firing a new request
// purely on a fixed timer -- without waiting for the previous one to come
// back -- lets a backlog build up under a sustained fast spin: measured via
// log.txt, per-call latency grew from ~78ms to ~334ms over an 8-tick burst
// spaced 40ms apart, because each request queued up behind the ones ahead
// of it. So flushes are now gated on "is a request already in flight for
// this context" rather than purely on elapsed time: FLUSH_MS (a small
// debounce) merges ticks landing in the same instant into one call, and
// once a request is in flight, any further ticks just keep accumulating in
// pendingDelta and get swept up into the *next* call the moment the current
// one returns -- so latency-per-visible-step stays bounded by the server's
// actual per-call cost instead of growing with backlog.
const FLUSH_MS = 20;
const pendingDelta = new Map(); // context -> accumulated step delta not yet sent
const flushState = new Map(); // context -> 'idle' | 'scheduled' | 'inflight'

function targetCmd(op, settings, extra) {
  return {
    op,
    mode: settings.processMode === 'byname' ? 'byname' : 'foreground',
    processName: settings.processName || '',
    ...extra,
  };
}

function applyResult(context, result) {
  if (!result || !result.ok) {
    // PS call failed/timed out, or no matching audio session (app not
    // running / hasn't opened one yet). Leave display as-is on hard
    // failure; show "--" for the known "no session" case.
    if (result && !result.ok) plugin.setTitle(context, '--');
    return;
  }
  plugin.setTitle(context, String(result.volume));
  plugin.setState(context, result.muted ? 1 : 0);
}

async function runOp(cmd, context) {
  const started = Date.now();
  try {
    const result = await volumeServer.request(cmd);
    log(`op ${cmd.op} context=${context} took ${Date.now() - started}ms result=${JSON.stringify(result)}`);
    applyResult(context, result);
  } catch (err) {
    log(`op ${cmd.op} context=${context} failed after ${Date.now() - started}ms: ${err.message}`);
  }
}

function flushRotate(context, settings) {
  const delta = pendingDelta.get(context) || 0;
  pendingDelta.set(context, 0);
  if (delta === 0) return Promise.resolve();
  return runOp(targetCmd('change', settings, { delta }), context);
}

// See the coalescing comment above: schedules at most one in-flight rotate
// request per context. `immediate` skips the FLUSH_MS debounce -- used when
// draining a backlog that accumulated while the previous request for this
// context was still in flight, so it applies the moment the server is free
// instead of adding another fixed delay on top.
function scheduleFlush(context, settings, immediate) {
  if ((flushState.get(context) || 'idle') !== 'idle') return; // already scheduled/in-flight; it'll pick up new deltas when it runs
  flushState.set(context, 'scheduled');
  const run = () => {
    flushState.set(context, 'inflight');
    flushRotate(context, settings).finally(() => {
      flushState.set(context, 'idle');
      if ((pendingDelta.get(context) || 0) !== 0) scheduleFlush(context, settings, true);
    });
  };
  if (immediate) run();
  else setTimeout(run, FLUSH_MS);
}

const plugin = new Plugins();

// Start compiling the COM interop in the background immediately, well
// before the user's first knob turn, instead of paying that cost on the
// first actual volume request.
volumeServer.start();

plugin.volumecontrol = new Actions({
  default: { processMode: 'foreground', processName: '', step: 5 },

  _willAppear({ context }) {
    const settings = this.data[context];
    runOp(targetCmd('get', settings), context);
  },

  dialRotate({ context, payload }) {
    const settings = this.data[context] || this.default;
    const step = Number(settings.step) || 5;
    const delta = (payload?.ticks < 0 ? -step : step);
    pendingDelta.set(context, (pendingDelta.get(context) || 0) + delta);
    scheduleFlush(context, settings, false);
  },

  // Physical click of the knob, or a press when this action sits on a
  // regular key -- toggles mute. (Spec said "stop"; there's no separate
  // "stop playback" concept for a generic per-app volume control the way
  // there is for a media-player-specific plugin, so this is implemented as
  // mute/unmute toggle. Flagging this interpretation for confirmation.)
  dialDown({ context }) {
    const settings = this.data[context] || this.default;
    runOp(targetCmd('mute', settings), context);
  },
  keyDown({ context }) {
    const settings = this.data[context] || this.default;
    runOp(targetCmd('mute', settings), context);
  },

  // The PI's "By Name" field asks us for the live process list to populate
  // its dropdown. Protocol verified against the real installed
  // com.hotspot.streamdock.system.monitor.sdPlugin ("Custom System Monitor"),
  // which uses this exact same sendToPlugin -> sendToPropertyInspector
  // round trip to populate its own dynamic dropdowns.
  async sendToPlugin(data) {
    const { context, action, payload } = data;
    if (payload?.event !== 'requestProcessList') return;
    try {
      const result = await volumeServer.request({ op: 'list' });
      plugin.sendToPropertyInspector(context, action, { event: 'processList', processes: result.ok ? result.processes : [] });
    } catch (err) {
      log('requestProcessList failed: ' + err.message);
      plugin.sendToPropertyInspector(context, action, { event: 'processList', processes: [] });
    }
  },
});

// Standard Elgato-style PI entry point: the host loads this HTML page and
// calls window.connectElgatoStreamDeckSocket(port, uuid, registerEvent, info, actionInfo).
// Verified against the real installed com.mirabox.streamdock.spotify.sdPlugin's
// propertyInspector/utils/action.js, which uses this exact same signature/order.
//
// The "By Name" dropdown is populated live from the plugin backend (which
// shells out to Get-Process) rather than being a static list, using the
// sendToPlugin/sendToPropertyInspector round trip -- verified against the
// real installed com.hotspot.streamdock.system.monitor.sdPlugin's ("Custom
// System Monitor") dynamic-dropdown PI, which uses this exact protocol.
//
// Important: the dropdown is *only* a convenience picker at configuration
// time. What actually gets persisted and matched at runtime is still just
// the process name string (e.g. "YouTube Music") -- identical to the old
// free-text field, and to how volume.ps1 already matches by name (never by
// PID/window handle). So a name picked from the dropdown survives the
// target app being restarted exactly as well as a hand-typed one did: the
// PID changes across restarts, the name doesn't, and matching is by name.

const DEFAULTS = { processMode: 'foreground', processName: '', step: 5 };
const OTHER_VALUE = '__other__';

const $processMode = document.getElementById('processMode');
const $processNameRow = document.getElementById('processNameRow');
const $processNameSelect = document.getElementById('processNameSelect');
const $processName = document.getElementById('processName');
const $processNameHint = document.getElementById('processNameHint');
const $step = document.getElementById('step');
const $stepValue = document.getElementById('stepValue');
const $color = document.getElementById('color');

// Until one is picked: red for YouTube players, blue for the rest (as the plugin draws it).
// The foreground app changes as you go, so its swatch shows blue.
function showColor() {
  const youtube = settings.processMode === 'byname' && /ytm|youtube/i.test(settings.processName);
  $color.value = settings.color || (youtube ? '#ff3b30' : '#2f80ff');
}

let ws = null;
let context = null;
let actionUUID = null;
let settings = { ...DEFAULTS };
let processList = null; // null = not fetched yet; array once the backend replies

function applySettings(newSettings) {
  settings = { ...DEFAULTS, ...newSettings };
  $processMode.value = settings.processMode;
  $processName.value = settings.processName;
  $step.value = settings.step;
  $stepValue.textContent = settings.step;
  showColor();
  syncVisibility();
  populateProcessDropdown();
}

function syncVisibility() {
  $processNameRow.style.display = settings.processMode === 'byname' ? 'flex' : 'none';
}

function showManualEntry(show) {
  $processName.style.display = show ? 'block' : 'none';
  $processNameHint.style.display = show ? 'block' : 'none';
}

// Rebuilds the <select> from the last process list the backend sent us.
// Mirrors the "Custom System Monitor" plugin's handling of a configured
// value that's no longer present in a freshly-fetched list: keep it
// selectable (marked, here, "(not running)") instead of silently dropping
// it -- the persisted setting is still valid, it'll just start matching
// again once that app launches.
function populateProcessDropdown() {
  if (processList === null) return; // haven't heard back from the backend yet
  $processNameSelect.replaceChildren(); // clear existing <option>s (no untrusted HTML involved -- options below are built via createElement + textContent)

  const current = settings.processName;
  const currentIsListed = current && processList.includes(current);

  if (current && !currentIsListed) {
    const opt = document.createElement('option');
    opt.value = current;
    opt.textContent = `${current} (not running)`;
    $processNameSelect.appendChild(opt);
  }

  for (const name of processList) {
    const opt = document.createElement('option');
    opt.value = name;
    opt.textContent = name;
    $processNameSelect.appendChild(opt);
  }

  const otherOpt = document.createElement('option');
  otherOpt.value = OTHER_VALUE;
  otherOpt.textContent = 'Other... (type manually)';
  $processNameSelect.appendChild(otherOpt);

  if (current) {
    $processNameSelect.value = current;
    showManualEntry(false);
  } else {
    $processNameSelect.value = OTHER_VALUE;
    showManualEntry(true);
  }
}

function save() {
  if (!ws || ws.readyState !== WebSocket.OPEN) return;
  ws.send(JSON.stringify({ event: 'setSettings', context, payload: settings }));
}

function requestProcessList() {
  if (!ws || ws.readyState !== WebSocket.OPEN || !actionUUID) return;
  ws.send(JSON.stringify({ event: 'sendToPlugin', context, action: actionUUID, payload: { event: 'requestProcessList' } }));
}

$processMode.addEventListener('change', () => {
  settings.processMode = $processMode.value;
  showColor();
  syncVisibility();
  save();
});

$color.addEventListener('input', () => {
  settings.color = $color.value;
  save();
});

$processNameSelect.addEventListener('change', () => {
  const v = $processNameSelect.value;
  if (v === OTHER_VALUE) {
    settings.processName = $processName.value || '';
    showManualEntry(true);
  } else {
    settings.processName = v;
    showManualEntry(false);
  }
  save();
});

$processName.addEventListener('input', () => {
  settings.processName = $processName.value;
  save();
});

$step.addEventListener('input', () => {
  settings.step = Number($step.value);
  $stepValue.textContent = settings.step;
  save();
});

function connectElgatoStreamDeckSocket(inPort, inUUID, inRegisterEvent, inInfo, inActionInfo) {
  context = inUUID;
  let actionInfo = {};
  try { actionInfo = JSON.parse(inActionInfo); } catch { }
  actionUUID = actionInfo?.action || null;
  if (actionInfo?.payload?.settings) applySettings(actionInfo.payload.settings);

  ws = new WebSocket('ws://127.0.0.1:' + inPort);
  ws.onopen = () => {
    ws.send(JSON.stringify({ event: inRegisterEvent, uuid: inUUID }));
    requestProcessList();
  };
  ws.onmessage = (e) => {
    const data = JSON.parse(e.data);
    if (data.event === 'didReceiveSettings') {
      applySettings(data.payload?.settings || {});
    } else if (data.event === 'sendToPropertyInspector' && data.payload?.event === 'processList') {
      processList = data.payload.processes || [];
      populateProcessDropdown();
    }
  };
}

// Make it reachable as a global the same way action.js does (some hosts look
// up window.connectElgatoStreamDeckSocket explicitly rather than relying on
// the top-level function declaration alone).
window.connectElgatoStreamDeckSocket = connectElgatoStreamDeckSocket;

syncVisibility();

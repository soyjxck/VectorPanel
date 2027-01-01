// A local simulation of the desktop menu. It only changes the sample scene.
(() => {
  const section = document.querySelector('#overlay');
  const find = selector => section.querySelector(selector);
  const row = action => find('[data-action="' + action + '"]');
  const menu = find('#demo-menu');
  const open = find('#demo-open');
  const close = find('#demo-close');
  const player = find('#demo-play');
  const notice = find('.demo-notice');
  const timer = find('.demo-timer');
  const hud = find('.demo-hud');
  const graph = find('.hud-title polyline');
  const initialPoints = graph.getAttribute('points');
  const samples = [144, 142, 140, 135, 142, 143, 144, 142, 141, 137, 143, 144];
  const reducedMotion = matchMedia('(prefers-reduced-motion: reduce)');
  let recording, replay, mic, stats, started;
  let clock, noticeTimeout, demoTimeout;

  function updateReadings() {
    const seconds = Math.floor((performance.now() - started) / 1000);
    const elapsed = new Date(seconds * 1000).toISOString().slice(11, 19);
    const mode = recording ? (replay ? 'Record + replay' : 'Recording') : 'Replay on';
    timer.textContent = mode + ' · ' + elapsed + (mic ? ' · Mic live' : ' · Mic off');
    row('record').querySelector('small').textContent = recording ? elapsed : 'Start';
    row('replay').querySelector('small').textContent = replay ? elapsed : 'Off';

    const index = reducedMotion.matches || !clock ? 0 : seconds % samples.length;
    const fps = samples[index];
    find('#demo-fps').textContent = fps.toFixed(1);
    find('#demo-frame').textContent = (1000 / fps).toFixed(2) + ' ms';
    find('#demo-load').textContent = (96 + index % 4) + '%';
    find('#demo-power').textContent = (263 + index) + ' W';
    if (!index) {
      graph.setAttribute('points', initialPoints);
    } else {
      const points = initialPoints.split(' ').map((point, i, all) =>
        (i * 4) + ',' + all[(i + index) % all.length].split(',')[1]);
      graph.setAttribute('points', points.join(' '));
    }
  }

  function render() {
    const active = recording || replay;
    timer.hidden = !active || !menu.hidden;
    timer.classList.toggle('recording', recording);
    row('record').querySelector('span').textContent = recording ? 'Stop recording' : 'Record';
    row('replay').querySelector('span').textContent = replay ? 'Turn off replay' : 'Instant replay';
    row('record').classList.toggle('active', recording);
    row('replay').classList.toggle('active', replay);
    row('save').disabled = !replay;
    row('stats').setAttribute('aria-pressed', String(stats));
    row('stats').querySelector('small').textContent = stats ? 'On' : 'Off';
    row('mic').setAttribute('aria-pressed', String(mic));
    row('mic').querySelector('small').textContent = mic ? 'On' : 'Off';
    hud.hidden = !stats;
    clearInterval(clock);
    clock = active ? setInterval(updateReadings, 1000) : null;
    updateReadings();
  }

  function showMenu(visible, focus = false) {
    clearTimeout(noticeTimeout);
    notice.textContent = '';
    menu.hidden = !visible;
    open.hidden = visible;
    render();
    if (focus) (visible ? close : open).focus({preventScroll:true});
  }

  function act(action, manual) {
    let message;
    switch (action) {
      case 'shot':
        message = 'Screenshot saved to Gallery';
        break;
      case 'record':
        recording = !recording;
        started = performance.now();
        message = recording ? (replay ? 'Recording and instant replay on' : 'Recording started')
                            : 'Video saved to Gallery';
        break;
      case 'replay':
        replay = !replay;
        if (!recording) started = performance.now();
        message = replay ? 'Instant replay started' : (recording ? 'Replay off. Recording continues.' : 'Replay off');
        break;
      case 'save':
        if (!replay) return;
        message = 'Saving replay';
        break;
      case 'stats':
        stats = !stats;
        message = stats ? 'Statistics on' : 'Statistics off';
        break;
      case 'mic':
        mic = !mic;
        message = mic ? 'Demo microphone on' : 'Demo microphone off';
        break;
      default: return;
    }
    showMenu(false, manual);
    notice.textContent = message;
    const hideNotice = () => { notice.textContent = ''; };
    if (action === 'save') {
      noticeTimeout = setTimeout(() => {
        notice.textContent = 'Video saved to Gallery';
        noticeTimeout = setTimeout(hideNotice, 2300);
      }, 700);
    } else {
      noticeTimeout = setTimeout(hideNotice, 3000);
    }
  }

  function stopDemo() {
    clearTimeout(demoTimeout);
    demoTimeout = null;
    find('.highlight')?.classList.remove('highlight');
    player.querySelector('span').textContent = 'Play demo';
    player.querySelector('use').setAttribute('href', '#play');
  }

  function reset() {
    stopDemo();
    recording = replay = mic = false;
    stats = true;
    started = performance.now();
    showMenu(true);
  }

  // The walkthrough and the visitor operate the same buttons. A click takes over.
  function playDemo() {
    reset();
    if (find('.simulation').getBoundingClientRect().bottom > innerHeight) {
      find('.demo-heading').scrollIntoView({block: 'start'});
    }
    player.querySelector('span').textContent = 'Stop demo';
    player.querySelector('use').setAttribute('href', '#stop');
    const sequence = ['replay', 'record', 'save', 'record'];
    function next() {
      showMenu(true);
      const action = sequence.shift();
      if (!action) {
        stopDemo();
        return;
      }
      row(action).classList.add('highlight');
      demoTimeout = setTimeout(() => {
        row(action).classList.remove('highlight');
        act(action, false);
        demoTimeout = setTimeout(next, 3100);
      }, 1100);
    }
    next();
  }

  player.addEventListener('click', () => demoTimeout ? reset() : playDemo());
  find('#demo-reset').addEventListener('click', reset);
  open.addEventListener('click', () => { stopDemo(); showMenu(true, true); });
  close.addEventListener('click', () => { stopDemo(); showMenu(false, true); });
  menu.addEventListener('click', event => {
    const button = event.target.closest('[data-action]');
    if (!button) return;
    stopDemo();
    act(button.dataset.action, true);
  });
  section.addEventListener('keydown', event => {
    if (event.repeat || event.ctrlKey || event.metaKey || event.shiftKey) return;
    const toggle = event.altKey && event.code === 'KeyZ';
    if (toggle || (event.key === 'Escape' && !menu.hidden)) {
      event.preventDefault();
      stopDemo();
      showMenu(menu.hidden, true);
    }
  });
  reset();
})();
